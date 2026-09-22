//! Purpose is independent of the in-game tab. A ritual reward can be a ticket,
//! an experience aid or a crafting input; the tab alone cannot decide that.

use ptt_core::Game;
use ptt_settings::{MarketTuning, UiLanguage};
use ptt_strategy::{ExchangeAnalysis, ExchangePriceSource};
use ptt_trade_domain::{MarketAssetId, Ratio};
use ptt_workflows::{
    StockAssessment, StockCheckKind, StockCheckState, StockCheckValue, StockThresholds, StockUse,
};

use crate::report_text::{fill, pick, signed_percent_from_basis_points};

const CORE_CRAFTS: &[&str] = &[
    "chaos-orb",
    "divine-orb",
    "exalted-orb",
    "fracturing-orb",
    "hinekoras-lock",
    "mirror-of-kalandra",
];

// Conservative allowlist for equipment crafting. Unknown/new rewards stay inspectable
// in the all-purpose view, but do not acquire a consumption claim from their category.
const POE2_CRAFTS: &[&str] = &[
    "greater-exalted-orb",
    "perfect-exalted-orb",
    "greater-chaos-orb",
    "perfect-chaos-orb",
    "greater-regal-orb",
    "perfect-regal-orb",
    "regal-orb",
    "vaal-orb",
    "orb-of-alchemy",
    "orb-of-chance",
    "orb-of-annulment",
    "augmentation-orb",
    "transmutation-orb",
    "greater-augmentation-orb",
    "perfect-augmentation-orb",
    "greater-transmutation-orb",
    "perfect-transmutation-orb",
    "broken-jawbone",
    "preserved-jawbone",
    "ancient-jawbone",
    "broken-rib",
    "preserved-rib",
    "ancient-rib",
    "broken-clavicle",
    "preserved-clavicle",
    "ancient-clavicle",
    "altered-collarbone",
    "omen-of-abyssal-echoes",
    "omen-of-the-sovereign",
    "omen-of-the-liege",
    "omen-of-the-blackblooded",
    "omen-of-putrefaction",
    "omen-of-light",
    "omen-of-sinistral-necromancy",
    "omen-of-dextral-necromancy",
    "omen-of-sinistral-exaltation",
    "omen-of-dextral-exaltation",
    "omen-of-catalysing-exaltation",
    "omen-of-whittling",
    "omen-of-sinistral-erasure",
    "omen-of-dextral-erasure",
    "omen-of-sinistral-annulment",
    "omen-of-dextral-annulment",
    "omen-of-chance",
    "omen-of-the-ancients",
    "omen-of-dextral-crystallisation",
    "omen-of-sinistral-crystallisation",
    "omen-of-greater-exaltation",
    "omen-of-sinistral-alchemy",
    "omen-of-dextral-alchemy",
    "omen-of-sinistral-coronation",
    "omen-of-dextral-coronation",
    "omen-of-homogenising-coronation",
    "omen-of-corruption",
    "omen-of-homogenising-exaltation",
    "omen-of-greater-annulment",
];

pub fn stock_use(game: Game, id: &MarketAssetId, tuning: &MarketTuning) -> StockUse {
    if tuning
        .settlement_assets
        .iter()
        .any(|slug| slug.replace('_', "-") == id.as_str())
    {
        StockUse::Settlement
    } else if CORE_CRAFTS.contains(&id.as_str())
        || (game == Game::Poe2 && POE2_CRAFTS.contains(&id.as_str()))
    {
        StockUse::RepeatCrafting
    } else {
        StockUse::Other
    }
}

pub fn stock_minimum(value: &str) -> Option<Ratio> {
    Ratio::parse(&format!("{}:1", value.trim())).ok()
}

pub fn stock_thresholds(tuning: &MarketTuning, anchor: &MarketAssetId) -> StockThresholds {
    StockThresholds {
        minimum_price: tuning
            .exchange
            .analysis_min_prices
            .get(anchor.as_str())
            .and_then(|value| stock_minimum(value)),
        discount_bps: tuning.exchange.analysis_discount_bps.clamp(100, 9_000),
        minimum_daily_units: tuning.exchange.analysis_min_daily_units,
    }
}

#[derive(Clone, Debug)]
pub struct StockCheckText {
    pub label: String,
    pub detail: String,
    pub state: StockCheckState,
}

/// Keep the numbers behind every judgment visible, including checks after the first failure.
pub fn assessment_details(
    assessment: &StockAssessment,
    language: UiLanguage,
    anchor_name: &str,
) -> Vec<StockCheckText> {
    let historical = assessment.checks.iter().any(|check| {
        matches!(
            check.value,
            StockCheckValue::Freshness {
                historical: true,
                ..
            }
        )
    });
    let missing = pick(language, "not available", "缺少数据");
    assessment
        .checks
        .iter()
        .map(|check| {
            use StockCheckKind as K;
            use StockCheckValue as V;
            let label = match check.kind {
                K::Coverage => pick(language, "Data coverage", "数据覆盖"),
                K::Freshness => pick(language, "Price time", "价格时间"),
                K::DirectPricing => pick(language, "Pricing source", "定价来源"),
                K::Purpose => pick(language, "Purpose", "用途"),
                K::DailyPricing => pick(language, "Daily pricing sample", "每日定价样本"),
                K::CurrentPricing if historical => pick(language, "Selected day sample", "终日定价样本"),
                K::CurrentPricing => pick(language, "Latest hourly sample", "最新小时样本"),
                K::MinimumPrice => pick(language, "Unit price floor", "单价门槛"),
                K::MeanDiscount => pick(language, "Versus 7-day mean", "较7日均价"),
                K::MedianDiscount => pick(language, "Versus 7-day median", "较7日中位价"),
                K::Trend => pick(language, "3-day price change", "近3日涨跌"),
                K::LatestMove => pick(language, "Latest price change", "最新价格涨跌"),
                K::DailyActivity => pick(language, "Recent traded units", "近期成交件数"),
                K::ActivityChange => pick(language, "Traded units change", "成交件数变化"),
            };
            let detail = match &check.value {
                V::Coverage { complete_days, priced_days } => fill(
                    pick(language,
                        "{} / 7 complete days; {} / 7 priced days. Requires all 7 of each and a current price.",
                        "完整日 {} / 7；有价日 {} / 7。要求两项均满7日，且现价有记录。"),
                    &[&complete_days.to_string(), &priced_days.to_string()],
                ),
                V::Freshness { historical: true, .. } => pick(language,
                    "Historical view uses the selected day's price; no current hourly sample is required.",
                    "历史视角使用所选终日的价格，不要求当前小时数据。").to_owned(),
                V::Freshness { price_hour, now_hour, maximum_hours, .. } => {
                    let hour = price_hour.map_or_else(|| missing.to_owned(), |hour| utc_hour(hour, language));
                    let age = price_hour.map_or_else(|| missing.to_owned(), |hour| {
                        let seconds = i128::from(*now_hour) - i128::from(hour);
                        if seconds < 0 {
                            fill(pick(language, "{} minutes in the future", "超前 {} 分钟"), &[&(-seconds / 60).to_string()])
                        } else {
                            fill(pick(language, "{} h {} min", "{} 小时 {} 分钟"),
                                &[&(seconds / 3600).to_string(), &((seconds % 3600) / 60).to_string()])
                        }
                    });
                    fill(pick(language,
                        "Price hour {}; compared with {}, age {}. Requires age ≤ {} h and no future price.",
                        "价格小时 {}；相对 {} 的间隔为 {}。要求不晚于参考小时，且间隔 ≤ {} 小时。"),
                        &[&hour, &utc_hour(*now_hour, language), &age, &maximum_hours.to_string()])
                }
                V::DirectPricing { bridged_days, current_source } => {
                    let current = match current_source {
                        Some(ExchangePriceSource::Direct) => pick(language, "direct trades", "直接成交"),
                        Some(ExchangePriceSource::Via(_)) => pick(language, "converted price", "换算价"),
                        None => missing,
                    };
                    fill(pick(language,
                        "Current price: {}; {} converted days. Requires a direct current price and 0 converted days.",
                        "现价来源：{}；换算日 {} 天。要求现价直接定价，且换算日为0天。"),
                        &[current, &bridged_days.to_string()])
                }
                V::Purpose(use_kind) => {
                    let purpose = match use_kind {
                        StockUse::RepeatCrafting => pick(language, "repeated crafting input", "重复做装材料"),
                        StockUse::Settlement => pick(language, "user-set settlement currency", "用户设置的结算通货"),
                        StockUse::Other => pick(language, "other or unclassified", "其他或未分类"),
                    };
                    fill(pick(language,
                        "{}; the shortlist includes crafting inputs and user-set settlement currencies.",
                        "{}；候选范围为做装材料和用户设置的结算通货。"), &[purpose])
                }
                V::DailySamples { minimum_known, known_days, required_days, minimum } => {
                    let actual = minimum_known.map_or_else(|| missing.to_owned(), |value| value.to_string());
                    fill(pick(language,
                        "Thinnest known pricing day: {} units; samples known for {} / {} days ({} missing). Requires every day ≥ {} units.",
                        "已知日中最薄定价样本 {} 件；已有 {} / {} 日样本（缺 {} 日）。要求每天 ≥ {} 件。"),
                        &[&actual, &known_days.to_string(), &required_days.to_string(),
                            &required_days.saturating_sub(*known_days).to_string(), &minimum.to_string()])
                }
                V::Units { actual, minimum } => {
                    let actual = actual.map_or_else(|| missing.to_owned(), |value| value.to_string());
                    if check.kind == K::DailyActivity {
                        fill(pick(language,
                            "Last 3 days: {} units; requires ≥ {} units (daily floor {} × 3). Traded units, not consumption.",
                            "最近3日合计 {} 件；要求 ≥ {} 件（日均门槛 {} × 3）。这是成交件数，不是消耗件数。"),
                            &[&actual, &minimum.to_string(), &(minimum / 3).to_string()])
                    } else {
                        fill(pick(language, "Pricing sample: {} units; requires ≥ {} units.", "定价样本 {} 件；要求 ≥ {} 件。"),
                            &[&actual, &minimum.to_string()])
                    }
                }
                V::Price { actual, minimum } => {
                    let actual = actual.as_ref().map_or_else(|| missing.to_owned(), |value| pricing_text(value, anchor_name));
                    let minimum = minimum.as_ref().map_or_else(|| pick(language, "not set", "未设置").to_owned(),
                        |value| pricing_text(value, anchor_name));
                    fill(pick(language, "Actual {}; requires ≥ {}.", "实际 {}；要求 ≥ {}。"), &[&actual, &minimum])
                }
                V::Bps { actual, threshold } => {
                    let actual = actual.map_or_else(|| missing.to_owned(), signed_percent_from_basis_points);
                    let threshold = signed_percent_from_basis_points(*threshold);
                    let direction = if matches!(check.kind, K::MeanDiscount | K::MedianDiscount) { "≤" } else { "≥" };
                    fill(pick(language, "Actual {}; requires {} {}.", "实际 {}；要求 {} {}。"), &[&actual, direction, &threshold])
                }
            };
            StockCheckText { label: label.to_owned(), detail, state: check.state }
        })
        .collect()
}

/// Price facts stand on their own; failing a trading-volume rule is not a holding-value verdict.
pub fn analysis_summary(
    analysis: &ExchangeAnalysis,
    language: UiLanguage,
    anchor_name: &str,
) -> String {
    let reference_reading = |value: Option<i64>, name: &str| {
        let template = match value {
            Some(value) if value < 0 => pick(language, "below {}", "低于{}"),
            Some(value) if value > 0 => pick(language, "above {}", "高于{}"),
            Some(_) => pick(language, "level with {}", "与{}持平"),
            None => pick(language, "{} is unavailable", "缺少{}数据"),
        };
        fill(template, &[name])
    };
    let reference = match (analysis.vs_mean_bps, analysis.vs_median_bps) {
        (Some(mean), Some(median)) if mean < 0 && median < 0 => pick(
            language,
            "Below both the 7-day mean and median",
            "低于7日均价和中位价",
        )
        .to_owned(),
        (Some(mean), Some(median)) if mean > 0 && median > 0 => pick(
            language,
            "Above both the 7-day mean and median",
            "高于7日均价和中位价",
        )
        .to_owned(),
        (Some(0), Some(0)) => pick(
            language,
            "Level with both the 7-day mean and median",
            "与7日均价和中位价持平",
        )
        .to_owned(),
        (None, None) => pick(
            language,
            "Both the 7-day mean and median are unavailable",
            "缺少7日均价和中位价数据",
        )
        .to_owned(),
        (mean, median) => fill(
            pick(language, "{}, while {}", "{}，{}"),
            &[
                &reference_reading(mean, pick(language, "the 7-day mean", "7日均价")),
                &reference_reading(median, pick(language, "the 7-day median", "7日中位价")),
            ],
        ),
    };
    let trend = match analysis.trend_3d_bps {
        Some(0) => fill(
            pick(
                language,
                "unchanged against {} over the last 3 days",
                "近3日相对{}持平",
            ),
            &[anchor_name],
        ),
        Some(value) => {
            let magnitude = value.unsigned_abs();
            let percent = format!("{}.{:02}%", magnitude / 100, magnitude % 100);
            fill(
                if value < 0 {
                    pick(
                        language,
                        "weakened against {} by {} over the last 3 days",
                        "近3日相对{}走弱 {}",
                    )
                } else {
                    pick(
                        language,
                        "strengthened against {} by {} over the last 3 days",
                        "近3日相对{}走强 {}",
                    )
                },
                &[anchor_name, &percent],
            )
        }
        None => fill(
            pick(
                language,
                "the 3-day trend against {} is unavailable",
                "缺少近3日相对{}的趋势数据",
            ),
            &[anchor_name],
        ),
    };
    fill(pick(language, "{}; {}.", "{}；{}。"), &[&reference, &trend])
}

fn utc_hour(timestamp: i64, language: UiLanguage) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0).map_or_else(
        || pick(language, "invalid timestamp", "时间无效").to_owned(),
        |date| date.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

fn pricing_text(value: &Ratio, anchor_name: &str) -> String {
    let decimal = crate::exchange_export::ratio_decimal(value, 9);
    if decimal == "0" {
        format!("{}/{} {anchor_name}", value.numerator, value.denominator)
    } else {
        format!("{decimal} {anchor_name}")
    }
}

#[cfg(test)]
mod assessment_text_tests {
    use super::*;
    use ptt_workflows::{StockCheck, StockSignal};

    fn assessment(
        kind: StockCheckKind,
        state: StockCheckState,
        value: StockCheckValue,
    ) -> StockAssessment {
        StockAssessment {
            signal: StockSignal::Observe,
            checks: vec![StockCheck { kind, state, value }],
        }
    }

    #[test]
    fn a_known_thin_day_and_missing_days_are_both_visible() {
        let assessment = assessment(
            StockCheckKind::DailyPricing,
            StockCheckState::Unmet,
            StockCheckValue::DailySamples {
                minimum_known: Some(1),
                known_days: 6,
                required_days: 7,
                minimum: 20,
            },
        );
        let chinese = assessment_details(&assessment, UiLanguage::Chinese, "神圣石");
        assert_eq!(chinese[0].state, StockCheckState::Unmet);
        assert!(chinese[0].detail.contains("最薄定价样本 1 件"));
        assert!(chinese[0].detail.contains("6 / 7"));
        assert!(chinese[0].detail.contains("缺 1 日"));
        assert!(chinese[0].detail.contains("≥ 20"));
        let english = assessment_details(&assessment, UiLanguage::English, "Divine Orb");
        assert!(english[0].detail.contains("1 missing"));
        assert!(english[0].detail.contains("every day ≥ 20 units"));
    }

    #[test]
    fn historical_and_live_freshness_describe_their_own_evidence() {
        let historical = StockAssessment {
            signal: StockSignal::Observe,
            checks: vec![
                StockCheck {
                    kind: StockCheckKind::Freshness,
                    state: StockCheckState::Met,
                    value: StockCheckValue::Freshness {
                        historical: true,
                        price_hour: None,
                        now_hour: 3600,
                        maximum_hours: 6,
                    },
                },
                StockCheck {
                    kind: StockCheckKind::CurrentPricing,
                    state: StockCheckState::Met,
                    value: StockCheckValue::Units {
                        actual: Some(20),
                        minimum: 20,
                    },
                },
            ],
        };
        let details = assessment_details(&historical, UiLanguage::Chinese, "神圣石");
        assert!(details[0].detail.contains("不要求当前小时"));
        assert_eq!(details[1].label, "终日定价样本");
        let live = assessment(
            StockCheckKind::Freshness,
            StockCheckState::Unmet,
            StockCheckValue::Freshness {
                historical: false,
                price_hour: Some(7200),
                now_hour: 3600,
                maximum_hours: 6,
            },
        );
        let details = assessment_details(&live, UiLanguage::Chinese, "混沌石");
        assert!(details[0].detail.contains("超前 60 分钟"));
        assert!(details[0].detail.contains("1970-01-01 02:00 UTC"));
        assert!(details[0].detail.contains("≤ 6 小时"));
        let absent = assessment(
            StockCheckKind::Freshness,
            StockCheckState::Missing,
            StockCheckValue::Freshness {
                historical: false,
                price_hour: None,
                now_hour: 3600,
                maximum_hours: 6,
            },
        );
        let details = assessment_details(&absent, UiLanguage::English, "Chaos Orb");
        assert_eq!(details[0].state, StockCheckState::Missing);
        assert!(details[0].detail.contains("not available"));
    }

    #[test]
    fn activity_is_three_day_total_and_price_summary_keeps_missing_data_explicit() {
        let activity = assessment(
            StockCheckKind::DailyActivity,
            StockCheckState::Unmet,
            StockCheckValue::Units {
                actual: Some(40),
                minimum: 300,
            },
        );
        let details = assessment_details(&activity, UiLanguage::Chinese, "神圣石");
        assert!(details[0].detail.contains("最近3日合计 40 件"));
        assert!(details[0].detail.contains("日均门槛 100 × 3"));
        let end = chrono::NaiveDate::from_ymd_opt(2026, 9, 19).unwrap();
        let asset = |id| MarketAssetId::try_new(id).unwrap();
        let days: Vec<_> = (0..7)
            .map(|offset| ptt_strategy::ExchangePairDay {
                day: end - chrono::Days::new(offset),
                asset_a: asset("quote"),
                asset_b: asset("target"),
                volume_a: if offset < 3 { 8_000 } else { 10_000 },
                volume_b: 100,
            })
            .collect();
        let pulse = ptt_strategy::exchange_pulse(
            &days,
            &[],
            &asset("quote"),
            3,
            &ptt_strategy::AnalyticsThresholds::default(),
            None,
        );
        let mut data = ptt_strategy::exchange_analysis(&pulse.assets[0], end, true);
        data.vs_mean_bps = Some(-1_234);
        data.vs_median_bps = None;
        data.trend_3d_bps = Some(500);
        let chinese = analysis_summary(&data, UiLanguage::Chinese, "崇高石");
        assert_eq!(
            chinese,
            "低于7日均价，缺少7日中位价数据；近3日相对崇高石走强 5.00%。"
        );
        data.units_recent_3d = Some(0);
        data.units_change_bps = Some(-10_000);
        assert_eq!(
            analysis_summary(&data, UiLanguage::Chinese, "崇高石"),
            chinese
        );
        let english = analysis_summary(&data, UiLanguage::English, "Exalted Orb");
        assert!(english.contains("the 7-day median is unavailable"));
        assert!(english.contains("strengthened against Exalted Orb by 5.00%"));
        for (mean, median, expected) in [
            (Some(-1), Some(-1), "低于7日均价和中位价"),
            (Some(1), Some(1), "高于7日均价和中位价"),
            (Some(-1), Some(1), "低于7日均价，高于7日中位价"),
            (Some(1), Some(-1), "高于7日均价，低于7日中位价"),
            (Some(-1), Some(0), "低于7日均价，与7日中位价持平"),
            (Some(0), Some(-1), "与7日均价持平，低于7日中位价"),
            (Some(0), Some(0), "与7日均价和中位价持平"),
            (None, Some(-1), "缺少7日均价数据，低于7日中位价"),
            (None, None, "缺少7日均价和中位价数据"),
        ] {
            data.vs_mean_bps = mean;
            data.vs_median_bps = median;
            data.trend_3d_bps = Some(-600);
            assert_eq!(
                analysis_summary(&data, UiLanguage::Chinese, "神圣石"),
                format!("{expected}；近3日相对神圣石走弱 6.00%。")
            );
        }
        data.trend_3d_bps = Some(0);
        assert!(
            analysis_summary(&data, UiLanguage::Chinese, "混沌石")
                .ends_with("近3日相对混沌石持平。")
        );
        data.trend_3d_bps = None;
        assert!(
            analysis_summary(&data, UiLanguage::Chinese, "神圣石")
                .ends_with("缺少近3日相对神圣石的趋势数据。")
        );
        assert!(
            analysis_summary(&data, UiLanguage::English, "Divine Orb")
                .ends_with("the 3-day trend against Divine Orb is unavailable.")
        );
    }
}

#[cfg(test)]
mod use_tests {
    use super::*;

    #[test]
    fn crafting_allowlist_is_real_and_does_not_swallow_tickets_or_experience_omens() {
        let catalog = ptt_catalog::poe2();
        let mut seen = std::collections::BTreeSet::new();
        for id in CORE_CRAFTS.iter().chain(POE2_CRAFTS) {
            assert!(
                catalog.by_id(&id.replace('-', "_")).is_some(),
                "unknown {id}"
            );
            assert!(seen.insert(id), "duplicate {id}");
        }
        let tuning = MarketTuning::default();
        for id in [
            "head-of-the-king",
            "kulemaks-invitation",
            "omen-of-amelioration",
            "omen-of-refreshment",
        ] {
            assert_eq!(
                stock_use(Game::Poe2, &MarketAssetId::try_new(id).unwrap(), &tuning),
                StockUse::Other
            );
        }
    }

    #[test]
    fn changing_anchor_does_not_reinterpret_the_divine_floor() {
        let mut tuning = MarketTuning::default();
        let d = MarketAssetId::try_new("divine-orb").unwrap();
        let e = MarketAssetId::try_new("exalted-orb").unwrap();
        assert_eq!(
            stock_thresholds(&tuning, &d).minimum_price,
            Some(Ratio::parse("1:1").unwrap())
        );
        assert!(stock_thresholds(&tuning, &e).minimum_price.is_none());
        tuning
            .exchange
            .analysis_min_prices
            .insert("exalted-orb".into(), "500".into());
        assert_eq!(
            stock_thresholds(&tuning, &e).minimum_price,
            Some(Ratio::parse("500:1").unwrap())
        );
        assert_eq!(
            stock_thresholds(&tuning, &d).minimum_price,
            Some(Ratio::parse("1:1").unwrap())
        );
    }
}
