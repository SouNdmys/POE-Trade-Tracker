//! A shortlist for inspection, never an executable buy recommendation.

use ptt_strategy::{ExchangeAnalysis, ExchangePriceSource};
use ptt_trade_domain::Ratio;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockUse {
    RepeatCrafting,
    Settlement,
    Other,
}

#[derive(Clone, Debug)]
pub struct StockThresholds {
    pub minimum_price: Option<Ratio>,
    pub discount_bps: u32,
    pub minimum_daily_units: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum StockSignal {
    Observe,
    StillFalling,
    WeakActivity,
    MeanOnly,
    NoDiscount,
    Converted,
    ThinPricing,
    Stale,
    MissingData,
    OutOfScope,
    BelowFloor,
    SetMinimum,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockCheckKind {
    Coverage,
    Freshness,
    DirectPricing,
    Purpose,
    DailyPricing,
    CurrentPricing,
    MinimumPrice,
    MeanDiscount,
    MedianDiscount,
    Trend,
    LatestMove,
    DailyActivity,
    ActivityChange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockCheckState {
    Met,
    Unmet,
    Missing,
}

#[derive(Clone, Debug)]
pub enum StockCheckValue {
    Coverage {
        complete_days: u8,
        priced_days: usize,
    },
    Freshness {
        historical: bool,
        price_hour: Option<i64>,
        now_hour: i64,
        maximum_hours: i64,
    },
    DirectPricing {
        bridged_days: u8,
        current_source: Option<ExchangePriceSource>,
    },
    Purpose(StockUse),
    DailySamples {
        minimum_known: Option<u128>,
        known_days: usize,
        required_days: usize,
        minimum: u128,
    },
    Units {
        actual: Option<u128>,
        minimum: u128,
    },
    Price {
        actual: Option<Ratio>,
        minimum: Option<Ratio>,
    },
    Bps {
        actual: Option<i64>,
        threshold: i64,
    },
}

#[derive(Clone, Debug)]
pub struct StockCheck {
    pub kind: StockCheckKind,
    pub state: StockCheckState,
    pub value: StockCheckValue,
}

#[derive(Clone, Debug)]
pub struct StockAssessment {
    pub signal: StockSignal,
    pub checks: Vec<StockCheck>,
}

pub fn stock_assessment(
    analysis: &ExchangeAnalysis,
    use_kind: StockUse,
    thresholds: &StockThresholds,
    complete_days: u8,
    now_hour: i64,
) -> StockAssessment {
    use StockCheckKind as K;
    use StockCheckValue as V;
    let state = |condition: Option<bool>| match condition {
        Some(true) => StockCheckState::Met,
        Some(false) => StockCheckState::Unmet,
        None => StockCheckState::Missing,
    };
    let mut checks = Vec::new();
    let mut add = |kind, condition, value| {
        checks.push(StockCheck {
            kind,
            state: state(condition),
            value,
        })
    };
    add(
        K::Coverage,
        (complete_days == 7 && analysis.days.len() == 7 && analysis.current.is_some())
            .then_some(true),
        V::Coverage {
            complete_days,
            priced_days: analysis.days.len(),
        },
    );
    add(
        K::Freshness,
        if analysis.historical {
            Some(true)
        } else {
            analysis
                .price_hour
                .map(|hour| hour <= now_hour && now_hour.saturating_sub(hour) <= 6 * 3600)
        },
        V::Freshness {
            historical: analysis.historical,
            price_hour: analysis.price_hour,
            now_hour,
            maximum_hours: 6,
        },
    );
    add(
        K::DirectPricing,
        analysis.price_source.as_ref().map(|source| {
            analysis.bridged_days == 0 && matches!(source, ExchangePriceSource::Direct)
        }),
        V::DirectPricing {
            bridged_days: analysis.bridged_days,
            current_source: analysis.price_source.clone(),
        },
    );
    add(
        K::Purpose,
        Some(use_kind != StockUse::Other),
        V::Purpose(use_kind),
    );
    let known: Vec<_> = analysis
        .days
        .iter()
        .filter_map(|day| day.pricing_sample.map(|sample| sample.units))
        .collect();
    let daily_sample = known.iter().copied().min();
    let daily_met = if daily_sample.is_some_and(|units| units < MIN_DAILY_PRICING_UNITS) {
        Some(false)
    } else if known.len() == 7 {
        Some(true)
    } else {
        None
    };
    add(
        K::DailyPricing,
        daily_met,
        V::DailySamples {
            minimum_known: daily_sample,
            known_days: known.len(),
            required_days: 7,
            minimum: MIN_DAILY_PRICING_UNITS,
        },
    );
    let minimum = if analysis.historical {
        MIN_DAILY_PRICING_UNITS
    } else {
        MIN_HOURLY_PRICING_UNITS
    };
    let sample = analysis.pricing_sample.map(|sample| sample.units);
    add(
        K::CurrentPricing,
        sample.map(|units| units >= minimum),
        V::Units {
            actual: sample,
            minimum,
        },
    );
    add(
        K::MinimumPrice,
        analysis
            .current
            .as_ref()
            .zip(thresholds.minimum_price.as_ref())
            .map(|(actual, minimum)| actual.compare_value(minimum).is_ge()),
        V::Price {
            actual: analysis.current.clone(),
            minimum: thresholds.minimum_price.clone(),
        },
    );
    let discount = -i64::from(thresholds.discount_bps.clamp(100, 9_000));
    for (kind, actual, threshold, lower_is_better) in [
        (K::MeanDiscount, analysis.vs_mean_bps, discount, true),
        (K::MedianDiscount, analysis.vs_median_bps, discount, true),
        (K::Trend, analysis.trend_3d_bps, -500, false),
        (K::LatestMove, analysis.latest_move_bps, -200, false),
        (K::ActivityChange, analysis.units_change_bps, -3_000, false),
    ] {
        add(
            kind,
            actual.map(|actual| {
                if lower_is_better {
                    actual <= threshold
                } else {
                    actual >= threshold
                }
            }),
            V::Bps { actual, threshold },
        );
    }
    let minimum = u128::from(thresholds.minimum_daily_units) * 3;
    let actual = analysis.units_recent_3d.map(u128::from);
    add(
        K::DailyActivity,
        actual.map(|units| units >= minimum),
        V::Units { actual, minimum },
    );
    let met = |kind| {
        checks
            .iter()
            .find(|check| check.kind == kind)
            .unwrap()
            .state
            == StockCheckState::Met
    };
    // Priority is only the one-line summary. Every independent fact remains in checks.
    let signal = if !met(K::Coverage) {
        StockSignal::MissingData
    } else if !met(K::Freshness) {
        StockSignal::Stale
    } else if !met(K::DirectPricing) {
        StockSignal::Converted
    } else if !met(K::Purpose) {
        StockSignal::OutOfScope
    } else if !met(K::DailyPricing) || !met(K::CurrentPricing) {
        StockSignal::ThinPricing
    } else if thresholds.minimum_price.is_none() {
        StockSignal::SetMinimum
    } else if !met(K::MinimumPrice) {
        StockSignal::BelowFloor
    } else if checks
        .iter()
        .any(|check| check.state == StockCheckState::Missing)
    {
        StockSignal::MissingData
    } else if !met(K::MeanDiscount) {
        StockSignal::NoDiscount
    } else if !met(K::MedianDiscount) {
        StockSignal::MeanOnly
    } else if !met(K::Trend) || !met(K::LatestMove) {
        StockSignal::StillFalling
    } else if !met(K::DailyActivity) || !met(K::ActivityChange) {
        StockSignal::WeakActivity
    } else {
        StockSignal::Observe
    };
    StockAssessment { signal, checks }
}

pub fn stock_signal(
    analysis: &ExchangeAnalysis,
    use_kind: StockUse,
    thresholds: &StockThresholds,
    complete_days: u8,
    now_hour: i64,
) -> StockSignal {
    stock_assessment(analysis, use_kind, thresholds, complete_days, now_hour).signal
}

// These are a floor for extreme thinness, not a guarantee of reliability. The recent
// high-value cohort had at least 432 units/day and 8/hour; a 20/hour floor would reject mirrors.
pub const MIN_DAILY_PRICING_UNITS: u128 = 20;
pub const MIN_HOURLY_PRICING_UNITS: u128 = 5;

#[cfg(test)]
mod stock_tests {
    use super::*;
    use chrono::{Days, NaiveDate};
    use ptt_strategy::{AnalyticsThresholds, ExchangePairDay, exchange_analysis, exchange_pulse};
    use ptt_trade_domain::MarketAssetId;

    fn analysis() -> ExchangeAnalysis {
        let end = NaiveDate::from_ymd_opt(2026, 9, 19).unwrap();
        let asset = |id| MarketAssetId::try_new(id).unwrap();
        let days: Vec<_> = (0..7)
            .map(|offset| ExchangePairDay {
                day: end - Days::new(offset),
                asset_a: asset("quote"),
                asset_b: asset("target"),
                volume_a: if offset < 3 { 8_000 } else { 10_000 },
                volume_b: 100,
            })
            .collect();
        let pulse = exchange_pulse(
            &days,
            &[],
            &asset("quote"),
            3,
            &AnalyticsThresholds::default(),
            None,
        );
        exchange_analysis(&pulse.assets[0], end, true)
    }

    fn thresholds() -> StockThresholds {
        StockThresholds {
            minimum_price: Some(Ratio::from_parts(1, 1).unwrap()),
            discount_bps: 1_000,
            minimum_daily_units: 100,
        }
    }

    #[test]
    fn cheap_stable_active_crafting_is_an_observation_not_a_buy_order() {
        assert_eq!(
            stock_signal(&analysis(), StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::Observe
        );
        assert_eq!(
            stock_signal(&analysis(), StockUse::Other, &thresholds(), 7, 0),
            StockSignal::OutOfScope
        );
        assert_eq!(
            stock_signal(&analysis(), StockUse::Settlement, &thresholds(), 7, 0),
            StockSignal::Observe
        );
    }

    #[test]
    fn missing_coverage_conversions_and_stale_prices_cannot_be_candidates() {
        let mut data = analysis();
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 6, 0),
            StockSignal::MissingData
        );
        data.bridged_days = 1;
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::Converted
        );
        data.bridged_days = 0;
        data.historical = false;
        data.price_hour = Some(0);
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 7 * 3600),
            StockSignal::Stale
        );
    }

    #[test]
    fn a_spike_falling_price_and_shrinking_units_get_distinct_reasons() {
        let mut data = analysis();
        data.vs_median_bps = Some(0);
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::MeanOnly
        );
        data.vs_median_bps = Some(-2_000);
        data.trend_3d_bps = Some(-600);
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::StillFalling
        );
        data.trend_3d_bps = Some(0);
        data.units_change_bps = Some(-3_001);
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::WeakActivity
        );
    }

    #[test]
    fn minimum_is_in_the_selected_anchor_and_missing_is_not_one() {
        let data = analysis();
        let mut knobs = thresholds();
        knobs.minimum_price = None;
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &knobs, 7, 0),
            StockSignal::SetMinimum
        );
        knobs.minimum_price = Some(Ratio::from_parts(81, 1).unwrap());
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &knobs, 7, 0),
            StockSignal::BelowFloor
        );
    }

    #[test]
    fn activity_in_other_pairs_cannot_justify_a_one_unit_daily_price() {
        let end = NaiveDate::from_ymd_opt(2026, 9, 19).unwrap();
        let asset = |id| MarketAssetId::try_new(id).unwrap();
        let mut days = Vec::new();
        for offset in 0..7 {
            days.push(ExchangePairDay {
                day: end - Days::new(offset),
                asset_a: asset("quote"),
                asset_b: asset("target"),
                volume_a: if offset < 3 { 80 } else { 100 },
                volume_b: 1,
            });
            days.push(ExchangePairDay {
                day: end - Days::new(offset),
                asset_a: asset("other"),
                asset_b: asset("target"),
                volume_a: 99_900,
                volume_b: 999,
            });
        }
        let pulse = exchange_pulse(
            &days,
            &[],
            &asset("quote"),
            3,
            &AnalyticsThresholds::default(),
            None,
        );
        let target = pulse
            .assets
            .iter()
            .find(|row| row.asset_id == asset("target"))
            .unwrap();
        let data = exchange_analysis(target, end, true);
        assert_eq!(data.units_recent_3d, Some(3_000));
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::ThinPricing,
            "one priced unit a day is not supported by 999 units traded in a different pair"
        );
    }

    #[test]
    fn pricing_floors_are_inclusive_and_live_hours_have_their_own_floor() {
        let mut data = analysis();
        for day in &mut data.days {
            day.pricing_sample.as_mut().unwrap().units = MIN_DAILY_PRICING_UNITS;
        }
        data.pricing_sample.as_mut().unwrap().units = MIN_DAILY_PRICING_UNITS;
        let signal = |data: &ExchangeAnalysis| {
            stock_signal(data, StockUse::Settlement, &thresholds(), 7, 3600)
        };
        assert_eq!(signal(&data), StockSignal::Observe);
        data.days[0].pricing_sample.as_mut().unwrap().units -= 1;
        assert_eq!(signal(&data), StockSignal::ThinPricing);
        data.days[0].pricing_sample.as_mut().unwrap().units += 1;
        data.historical = false;
        data.price_hour = Some(3600);
        data.pricing_sample.as_mut().unwrap().units = MIN_HOURLY_PRICING_UNITS;
        assert_eq!(signal(&data), StockSignal::Observe);
        data.pricing_sample.as_mut().unwrap().units -= 1;
        assert_eq!(signal(&data), StockSignal::ThinPricing);
        data.pricing_sample = None;
        assert_eq!(signal(&data), StockSignal::ThinPricing);
    }

    #[test]
    fn assessment_keeps_simultaneous_failures_and_missing_facts() {
        let mut data = analysis();
        data.trend_3d_bps = Some(-600);
        data.units_change_bps = Some(-4000);
        let check = |data: &ExchangeAnalysis, kind| {
            stock_assessment(data, StockUse::RepeatCrafting, &thresholds(), 7, 0)
                .checks
                .into_iter()
                .find(|check| check.kind == kind)
                .unwrap()
                .state
        };
        assert_eq!(
            stock_signal(&data, StockUse::RepeatCrafting, &thresholds(), 7, 0),
            StockSignal::StillFalling
        );
        assert_eq!(check(&data, StockCheckKind::Trend), StockCheckState::Unmet);
        assert_eq!(
            check(&data, StockCheckKind::ActivityChange),
            StockCheckState::Unmet
        );
        assert_eq!(
            check(&data, StockCheckKind::MeanDiscount),
            StockCheckState::Met
        );
        data.units_change_bps = None;
        assert_eq!(
            check(&data, StockCheckKind::ActivityChange),
            StockCheckState::Missing
        );
        assert_eq!(check(&data, StockCheckKind::Trend), StockCheckState::Unmet);
    }

    #[test]
    fn known_thin_days_remain_visible_even_when_another_sample_is_missing() {
        let mut data = analysis();
        data.days[0].pricing_sample.as_mut().unwrap().units = 1;
        data.days[1].pricing_sample = None;
        let daily = |data: &ExchangeAnalysis| {
            stock_assessment(data, StockUse::RepeatCrafting, &thresholds(), 7, 0)
                .checks
                .into_iter()
                .find(|check| check.kind == StockCheckKind::DailyPricing)
                .unwrap()
                .state
        };
        assert_eq!(daily(&data), StockCheckState::Unmet);
        data.days[0].pricing_sample.as_mut().unwrap().units = 100;
        assert_eq!(daily(&data), StockCheckState::Missing);
        data.days.remove(1);
        assert_eq!(daily(&data), StockCheckState::Missing);
    }

    #[test]
    fn freshness_states_keep_the_six_hour_boundary_and_historical_exception() {
        let mut data = analysis();
        data.historical = false;
        let check = |data: &ExchangeAnalysis| {
            stock_assessment(data, StockUse::Settlement, &thresholds(), 7, 10 * 3600)
                .checks
                .into_iter()
                .find(|check| check.kind == StockCheckKind::Freshness)
                .unwrap()
                .state
        };
        data.price_hour = Some(4 * 3600);
        assert_eq!(check(&data), StockCheckState::Met);
        data.price_hour = Some(3 * 3600);
        assert_eq!(check(&data), StockCheckState::Unmet);
        data.price_hour = Some(11 * 3600);
        assert_eq!(check(&data), StockCheckState::Unmet);
        data.price_hour = None;
        assert_eq!(check(&data), StockCheckState::Missing);
        data.historical = true;
        assert_eq!(check(&data), StockCheckState::Met);
    }
}
