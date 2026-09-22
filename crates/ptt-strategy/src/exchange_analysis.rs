//! Short-window observations, separate from execution prices and liquidity.
//! Dates are kept: seven calendar days must not silently become seven old trades.

use chrono::{Days, NaiveDate};
use ptt_trade_domain::Ratio;

use crate::exchange_pulse::{
    ExchangeAssetPulse, ExchangeDayPoint, ExchangePriceSource, ExchangePricingSample,
};
use crate::market_analytics::bps_between;

#[derive(Clone, Debug)]
pub struct ExchangeAnalysis {
    pub start_day: NaiveDate,
    pub end_day: NaiveDate,
    pub days: Vec<ExchangeDayPoint>,
    pub historical: bool,
    pub current: Option<Ratio>,
    pub price_hour: Option<i64>,
    pub price_source: Option<ExchangePriceSource>,
    pub pricing_sample: Option<ExchangePricingSample>,
    /// Equal weight per day; rounded down by less than 1e-9 anchor units.
    /// This reference is approximate, never used as an execution rate.
    pub mean_7d: Option<Ratio>,
    pub median_7d: Option<Ratio>,
    pub vs_mean_bps: Option<i64>,
    pub vs_median_bps: Option<i64>,
    /// End day versus end day - 2, requiring all three calendar days.
    pub trend_3d_bps: Option<i64>,
    /// Live: latest hour versus last complete day. Historical: last day versus prior day.
    pub latest_move_bps: Option<i64>,
    pub units_recent_3d: Option<u64>,
    pub units_previous_3d: Option<u64>,
    pub units_change_bps: Option<i64>,
    pub bridged_days: u8,
}

pub fn exchange_analysis(
    asset: &ExchangeAssetPulse,
    end_day: NaiveDate,
    historical: bool,
) -> ExchangeAnalysis {
    let start_day = end_day - Days::new(6);
    let days: Vec<_> = asset
        .daily_history
        .iter()
        .filter(|point| (start_day..=end_day).contains(&point.day))
        .cloned()
        .collect();
    let at = |offset: u64| {
        days.iter()
            .find(|point| point.day == end_day - Days::new(offset))
    };
    let current = if historical {
        at(0).map(|point| point.value.clone())
    } else {
        asset.value_in_anchor.clone()
    };
    let price_source = if historical {
        at(0).map(|point| point.source.clone())
    } else {
        asset.latest_price_source.clone()
    };
    let mut prices: Vec<_> = days.iter().map(|point| point.value.clone()).collect();
    let pricing_sample = if historical {
        at(0).and_then(|point| point.pricing_sample)
    } else {
        asset.latest_pricing_sample
    };
    prices.sort_by(Ratio::compare_value);
    let mean_7d = (days.len() == 7).then(|| mean_price(&prices)).flatten();
    let median_7d = (days.len() == 7).then(|| prices[3].clone());
    let compare = |baseline: Option<&Ratio>| {
        baseline
            .zip(current.as_ref())
            .map(|(from, to)| bps_between(from, to))
    };
    let vs_mean_bps = compare(mean_7d.as_ref());
    let vs_median_bps = compare(median_7d.as_ref());
    let trend_3d_bps = at(2)
        .zip(at(1))
        .zip(at(0))
        .map(|((first, _), last)| bps_between(&first.value, &last.value));
    let latest_move_bps = compare(at(u64::from(historical)).map(|point| &point.value));
    let units = |offset| -> Option<u64> {
        (offset..offset + 3).try_fold(0u64, |sum, day| sum.checked_add(at(day)?.units))
    };
    let units_recent_3d = units(0);
    let units_previous_3d = units(3);
    let units_change_bps = units_previous_3d
        .zip(units_recent_3d)
        .and_then(|(previous, recent)| {
            if previous == 0 {
                return None;
            }
            let scaled = u128::from(recent) * 10_000 / u128::from(previous);
            Some(
                i64::try_from(scaled)
                    .unwrap_or(i64::MAX)
                    .saturating_sub(10_000),
            )
        });
    let bridged_days = days
        .iter()
        .filter(|point| matches!(point.source, ExchangePriceSource::Via(_)))
        .count() as u8;
    ExchangeAnalysis {
        start_day,
        end_day,
        days,
        historical,
        current,
        price_hour: if historical {
            None
        } else {
            asset.latest_price_hour
        },
        price_source,
        pricing_sample,
        mean_7d,
        median_7d,
        vs_mean_bps,
        vs_median_bps,
        trend_3d_bps,
        latest_move_bps,
        units_recent_3d,
        units_previous_3d,
        units_change_bps,
        bridged_days,
    }
}

fn mean_price(prices: &[Ratio]) -> Option<Ratio> {
    const SCALE: u128 = 1_000_000_000;
    let numerator = prices.iter().try_fold(0u128, |sum, price| {
        sum.checked_add(u128::from(price.numerator) * SCALE / u128::from(price.denominator))
    })?;
    let denominator = SCALE * prices.len() as u128;
    let mut a = numerator;
    let mut b = denominator;
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let divisor = a.max(1);
    Ratio::from_parts(
        u64::try_from(numerator / divisor).ok()?,
        u64::try_from(denominator / divisor).ok()?,
    )
    .ok()
}

#[cfg(test)]
mod analysis_tests {
    use super::*;
    use crate::{AnalyticsThresholds, ExchangePairDay, exchange_pulse};
    use ptt_trade_domain::MarketAssetId;

    fn day(offset: u64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 9, 10).unwrap() + Days::new(offset)
    }

    fn asset(prices: &[(u64, u64, u64)]) -> ExchangeAssetPulse {
        let quote = MarketAssetId::try_new("quote").unwrap();
        let target = MarketAssetId::try_new("target").unwrap();
        let days = prices
            .iter()
            .map(|(offset, price, units)| ExchangePairDay {
                day: day(*offset),
                asset_a: quote.clone(),
                asset_b: target.clone(),
                volume_a: price * units,
                volume_b: *units,
            })
            .collect::<Vec<_>>();
        exchange_pulse(&days, &[], &quote, 3, &AnalyticsThresholds::default(), None)
            .assets
            .remove(0)
    }

    #[test]
    fn fixed_week_excludes_older_and_future_prices_and_uses_three_days() {
        let mut points = vec![(0, 9_999, 1), (10, 9_999, 1)];
        points.extend((3..=9).map(|offset| (offset, if offset < 7 { 100 } else { 80 }, 100)));
        let analysis = exchange_analysis(&asset(&points), day(9), true);
        assert_eq!(analysis.days.len(), 7);
        assert_eq!(analysis.start_day, day(3));
        assert_eq!(analysis.current, Some(Ratio::from_parts(80, 1).unwrap()));
        assert_eq!(analysis.mean_7d, Some(Ratio::from_parts(640, 7).unwrap()));
        assert_eq!(analysis.median_7d, Some(Ratio::from_parts(100, 1).unwrap()));
        assert_eq!(analysis.trend_3d_bps, Some(0));
        assert_eq!(analysis.vs_median_bps, Some(-2_000));
        // Price fell, but actual traded units did not.
        assert_eq!(analysis.units_recent_3d, Some(300));
        assert_eq!(analysis.units_previous_3d, Some(300));
        assert_eq!(analysis.units_change_bps, Some(0));
    }

    #[test]
    fn missing_days_are_neither_zero_nor_replaced_by_old_data() {
        let points: Vec<_> = (0..=9)
            .filter(|offset| *offset != 7)
            .map(|offset| (offset, 100, 20))
            .collect();
        let analysis = exchange_analysis(&asset(&points), day(9), true);
        assert_eq!(analysis.days.len(), 6);
        assert!(analysis.mean_7d.is_none());
        assert!(analysis.median_7d.is_none());
        assert!(analysis.trend_3d_bps.is_none());
        assert!(analysis.units_recent_3d.is_none());
        assert_eq!(analysis.units_previous_3d, Some(60));
    }

    #[test]
    fn a_single_spike_does_not_change_the_median_into_a_discount() {
        let points: Vec<_> = (3..=9)
            .map(|offset| (offset, if offset == 3 { 200 } else { 100 }, 20))
            .collect();
        let analysis = exchange_analysis(&asset(&points), day(9), true);
        assert!(analysis.vs_mean_bps.unwrap() < -1_000);
        assert_eq!(analysis.vs_median_bps, Some(0));
    }

    #[test]
    fn live_current_keeps_its_hour_and_conversion_source() {
        let points: Vec<_> = (3..=9).map(|offset| (offset, 100, 20)).collect();
        let mut asset = asset(&points);
        asset.value_in_anchor = Some(Ratio::from_parts(80, 1).unwrap());
        asset.latest_price_hour = Some(42);
        asset.latest_price_source = Some(ExchangePriceSource::Via(
            MarketAssetId::try_new("bridge").unwrap(),
        ));
        let live = exchange_analysis(&asset, day(9), false);
        assert_eq!(live.price_hour, Some(42));
        assert_eq!(live.vs_mean_bps, Some(-2_000));
        assert_eq!(live.latest_move_bps, Some(-2_000));
        assert!(matches!(
            live.price_source,
            Some(ExchangePriceSource::Via(_))
        ));
        let history = exchange_analysis(&asset, day(9), true);
        assert_eq!(history.vs_mean_bps, Some(0));
        assert!(history.price_hour.is_none());
        assert_eq!(history.price_source, Some(ExchangePriceSource::Direct));
    }

    #[test]
    fn pricing_sample_tracks_the_point_and_excludes_other_pairs_and_future_days() {
        use crate::ExchangePairHour;
        let id = |s| MarketAssetId::try_new(s).unwrap();
        let days: Vec<_> = [
            (9, "quote", "target", 800, 10),
            (9, "target", "quote", 20, 1600),
            (9, "other", "target", 999, 999),
            (10, "quote", "target", 9999, 1),
        ]
        .into_iter()
        .map(|(offset, a, b, volume_a, volume_b)| ExchangePairDay {
            day: day(offset),
            asset_a: id(a),
            asset_b: id(b),
            volume_a,
            volume_b,
        })
        .collect();
        let hours: Vec<_> = [
            (0, "quote", "target", 800, 10),
            (3600, "target", "quote", 5, 400),
            (3600, "quote", "target", 160, 2),
            (3600, "other", "target", 999, 999),
        ]
        .into_iter()
        .map(|(hour_ts, a, b, volume_a, volume_b)| ExchangePairHour {
            hour_ts,
            asset_a: id(a),
            asset_b: id(b),
            volume_a,
            volume_b,
            lowest_stock_a: 0,
            highest_stock_a: 0,
            lowest_stock_b: 0,
            highest_stock_b: 0,
        })
        .collect();
        let pulse = exchange_pulse(
            &days,
            &hours,
            &id("quote"),
            3,
            &AnalyticsThresholds::default(),
            None,
        );
        let target = pulse
            .assets
            .iter()
            .find(|row| row.asset_id == id("target"))
            .unwrap();
        let historical = exchange_analysis(target, day(9), true);
        assert_eq!(
            historical.pricing_sample,
            Some(ExchangePricingSample {
                units: 30,
                anchor_units: 2400
            })
        );
        assert_eq!(historical.days[0].units, 1029);
        assert_eq!(historical.current, Some(Ratio::from_parts(80, 1).unwrap()));
        let live = exchange_analysis(target, day(9), false);
        assert_eq!(live.price_hour, Some(3600));
        assert_eq!(
            live.pricing_sample,
            Some(ExchangePricingSample {
                units: 7,
                anchor_units: 560
            })
        );
        assert_eq!(live.current, historical.current);
    }
}
