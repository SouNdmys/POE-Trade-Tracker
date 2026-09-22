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

pub fn stock_signal(
    analysis: &ExchangeAnalysis,
    use_kind: StockUse,
    thresholds: &StockThresholds,
    complete_days: u8,
    now_hour: i64,
) -> StockSignal {
    let Some(current) = analysis.current.as_ref() else {
        return StockSignal::MissingData;
    };
    if complete_days != 7 || analysis.days.len() != 7 {
        return StockSignal::MissingData;
    }
    if !analysis.historical
        && analysis
            .price_hour
            .is_none_or(|hour| hour > now_hour || now_hour.saturating_sub(hour) > 6 * 3600)
    {
        return StockSignal::Stale;
    }
    if analysis.bridged_days > 0
        || !matches!(analysis.price_source, Some(ExchangePriceSource::Direct))
    {
        return StockSignal::Converted;
    }
    if use_kind == StockUse::Other {
        return StockSignal::OutOfScope;
    }
    if analysis.days.iter().any(|day| {
        day.pricing_sample
            .is_none_or(|sample| sample.units < MIN_DAILY_PRICING_UNITS)
    }) || analysis.pricing_sample.is_none_or(|sample| {
        sample.units
            < if analysis.historical {
                MIN_DAILY_PRICING_UNITS
            } else {
                MIN_HOURLY_PRICING_UNITS
            }
    }) {
        return StockSignal::ThinPricing;
    }
    let Some(minimum) = &thresholds.minimum_price else {
        return StockSignal::SetMinimum;
    };
    if current.compare_value(minimum).is_lt() {
        return StockSignal::BelowFloor;
    }
    let (Some(mean), Some(median), Some(trend), Some(latest), Some(units), Some(volume_change)) = (
        analysis.vs_mean_bps,
        analysis.vs_median_bps,
        analysis.trend_3d_bps,
        analysis.latest_move_bps,
        analysis.units_recent_3d,
        analysis.units_change_bps,
    ) else {
        return StockSignal::MissingData;
    };
    let discount = -i64::from(thresholds.discount_bps.clamp(100, 9_000));
    if mean > discount {
        return StockSignal::NoDiscount;
    }
    if median > discount {
        return StockSignal::MeanOnly;
    }
    if trend < -500 || latest < -200 {
        return StockSignal::StillFalling;
    }
    if u128::from(units) < u128::from(thresholds.minimum_daily_units) * 3 || volume_change < -3_000
    {
        return StockSignal::WeakActivity;
    }
    StockSignal::Observe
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
}
