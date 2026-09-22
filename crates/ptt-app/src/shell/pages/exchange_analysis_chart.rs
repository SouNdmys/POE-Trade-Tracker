//! Seven calendar slots keep missing days visible; an hourly quote is a separate observation.

use chrono::{Days, NaiveDate};
use gpui::{Div, IntoElement, ParentElement, Styled, div, px};
use gpui_component::StyledExt as _;
use ptt_runtime::domain::ExchangeAnalysis;
use ptt_trade_domain::Ratio;

use super::exchange::ratio_text;
use crate::theme::*;
use crate::ui::{kv_row, mono};

const WIDTH: f32 = 270.;
const PRICE_HEIGHT: f32 = 80.;
const UNITS_HEIGHT: f32 = 36.;
const DAILY_WIDTH_WITH_LATEST: f32 = 218.;
const LATEST_GAP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
struct DayPoint {
    price: f32,
    units: f32,
}

#[derive(Clone, Copy, Debug)]
struct ChartData {
    days: [Option<DayPoint>; 7],
    mean: Option<f32>,
    median: Option<f32>,
    latest: Option<f32>,
}

impl ChartData {
    fn prepare(analysis: &ExchangeAnalysis, missing_days: &[NaiveDate]) -> Self {
        let days = calendar_points(
            analysis.start_day,
            analysis.days.iter().map(|point| {
                (
                    point.day,
                    DayPoint {
                        price: plot_price(&point.value),
                        units: point.units as f32,
                    },
                )
            }),
            missing_days,
        );
        // Seven price records alone do not prove that all seven feed days were complete.
        let complete = days.iter().all(Option::is_some);
        Self {
            days,
            mean: complete
                .then_some(analysis.mean_7d.as_ref())
                .flatten()
                .map(plot_price),
            median: complete
                .then_some(analysis.median_7d.as_ref())
                .flatten()
                .map(plot_price),
            latest: if analysis.historical {
                None
            } else {
                analysis
                    .price_hour
                    .and_then(|hour| chrono::DateTime::from_timestamp(hour, 0))
                    .and(analysis.current.as_ref())
                    .map(plot_price)
            },
        }
    }

    fn daily_width(self) -> f32 {
        if self.latest.is_some() {
            DAILY_WIDTH_WITH_LATEST
        } else {
            WIDTH
        }
    }

    fn price_range(self) -> Option<(f32, f32)> {
        let values = self
            .days
            .iter()
            .flatten()
            .map(|point| point.price)
            .chain(self.mean)
            .chain(self.median)
            .chain(self.latest);
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for value in values {
            low = low.min(value);
            high = high.max(value);
        }
        if !low.is_finite() || !high.is_finite() {
            return None;
        }
        // A flat price belongs in the middle, and even a large hourly jump must stay on the plot.
        let padding = ((high - low) * 0.08).max(high.abs().max(f32::MIN_POSITIVE) * 0.02);
        Some((low - padding, high + padding))
    }
}

fn calendar_points(
    start: NaiveDate,
    points: impl IntoIterator<Item = (NaiveDate, DayPoint)>,
    missing_days: &[NaiveDate],
) -> [Option<DayPoint>; 7] {
    let mut days = [None; 7];
    for (date, point) in points {
        if missing_days.contains(&date) {
            continue;
        }
        if let Ok(index) = usize::try_from((date - start).num_days())
            && let Some(slot) = days.get_mut(index)
        {
            *slot = Some(point);
        }
    }
    days
}

fn plot_price(value: &Ratio) -> f32 {
    (value.numerator as f64 / value.denominator as f64) as f32
}

pub(super) fn render(
    analysis: &ExchangeAnalysis,
    missing_days: &[NaiveDate],
    text: &crate::i18n::Text,
) -> Div {
    let data = ChartData::prepare(analysis, missing_days);
    let mut heading = div()
        .h_flex()
        .justify_between()
        .child(mono(text.analysis_chart_daily).text_color(c(TEXT_DATA)));
    if data.latest.is_some() {
        heading = heading.child(mono(text.analysis_chart_latest).text_color(c(ACCENT_TEXT)));
    }
    let mut dates = div().h_flex().w(px(data.daily_width()));
    for offset in 0..7 {
        dates = dates.child(
            div()
                .w(px(data.daily_width() / 7.))
                .flex_none()
                .text_center()
                .child(mono(
                    (analysis.start_day + Days::new(offset))
                        .format("%d")
                        .to_string(),
                )),
        );
    }
    let mut chart = div()
        .w(px(WIDTH))
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(fs(FS_10))
        .text_color(c(TEXT_META))
        .child(heading)
        .child(price_canvas(data))
        .child(mono(text.analysis_chart_units))
        .child(units_canvas(data))
        .child(dates)
        .child(mono(format!(
            "{} – {} UTC",
            analysis.start_day.format("%m-%d"),
            analysis.end_day.format("%m-%d")
        )));
    if data.mean.is_some() {
        chart = chart.child(mono(format!(
            "— {}: {}",
            text.analysis_mean,
            analysis
                .mean_7d
                .as_ref()
                .map_or_else(|| "–".into(), ratio_text)
        )));
    }
    if data.median.is_some() {
        chart = chart.child(mono(format!(
            "··· {}: {}",
            text.analysis_median,
            analysis
                .median_7d
                .as_ref()
                .map_or_else(|| "–".into(), ratio_text)
        )));
    }
    if data.latest.is_some()
        && let Some(hour) = analysis
            .price_hour
            .and_then(|hour| chrono::DateTime::from_timestamp(hour, 0))
    {
        chart = chart.child(kv_row(
            text.analysis_chart_latest,
            &format!(
                "{} · {} UTC",
                analysis
                    .current
                    .as_ref()
                    .map_or_else(|| "–".into(), ratio_text),
                hour.format("%m-%d %H:00")
            ),
        ));
    }
    chart
}

fn price_canvas(data: ChartData) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let Some((low, high)) = data.price_range() else {
                return;
            };
            let origin = bounds.origin;
            let day_width = data.daily_width();
            let slot_width = day_width / 7.;
            let y = |price: f32| {
                origin.y + px(3. + (PRICE_HEIGHT - 6.) * (high - price) / (high - low))
            };
            let x = |index: usize| origin.x + px(slot_width * (index as f32 + 0.5));
            for (reference, dashed) in [(data.mean, false), (data.median, true)] {
                if let Some(reference) = reference {
                    let mut left = 0.;
                    while left < WIDTH {
                        let length = if dashed { 3. } else { WIDTH };
                        window.paint_quad(gpui::fill(
                            gpui::Bounds {
                                origin: gpui::point(origin.x + px(left), y(reference)),
                                size: gpui::size(px(length.min(WIDTH - left)), px(1.)),
                            },
                            c(if dashed { TEXT_GHOST } else { TEXT_DISABLED }),
                        ));
                        left += length + 3.;
                    }
                }
            }
            // Only adjacent complete days connect. The hourly point never enters this loop.
            for index in 0..7 {
                let Some(point) = data.days[index] else {
                    continue;
                };
                if index > 0
                    && let Some(previous) = data.days[index - 1]
                {
                    let mut stroke = gpui::PathBuilder::stroke(px(1.5));
                    stroke.move_to(gpui::point(x(index - 1), y(previous.price)));
                    stroke.line_to(gpui::point(x(index), y(point.price)));
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, c(TEXT_DATA));
                    }
                }
                window.paint_quad(gpui::fill(
                    gpui::Bounds {
                        origin: gpui::point(x(index) - px(1.5), y(point.price) - px(1.5)),
                        size: gpui::size(px(3.), px(3.)),
                    },
                    c(TEXT_DATA),
                ));
            }
            if let Some(latest) = data.latest {
                let separator = day_width + LATEST_GAP / 2.;
                let latest_x = day_width + LATEST_GAP + (WIDTH - day_width - LATEST_GAP) / 2.;
                window.paint_quad(gpui::fill(
                    gpui::Bounds {
                        origin: gpui::point(origin.x + px(separator), origin.y),
                        size: gpui::size(px(1.), px(PRICE_HEIGHT)),
                    },
                    c(HAIRLINE),
                ));
                window.paint_quad(gpui::fill(
                    gpui::Bounds {
                        origin: gpui::point(origin.x + px(latest_x - 2.5), y(latest) - px(2.5)),
                        size: gpui::size(px(5.), px(5.)),
                    },
                    c(ACCENT_TEXT),
                ));
            }
        },
    )
    .w(px(WIDTH))
    .h(px(PRICE_HEIGHT))
}

fn units_canvas(data: ChartData) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let max = data
                .days
                .iter()
                .flatten()
                .map(|point| point.units)
                .fold(0., f32::max);
            if max <= 0. {
                return;
            }
            let slot_width = data.daily_width() / 7.;
            let bar_width = (slot_width - 8.).min(20.);
            for (index, point) in data.days.iter().enumerate() {
                let Some(point) = point.filter(|point| point.units > 0.) else {
                    continue;
                };
                let height = (UNITS_HEIGHT * point.units / max).max(1.);
                window.paint_quad(gpui::fill(
                    gpui::Bounds {
                        origin: gpui::point(
                            bounds.origin.x
                                + px(slot_width * (index as f32 + 0.5) - bar_width / 2.),
                            bounds.origin.y + px(UNITS_HEIGHT - height),
                        ),
                        size: gpui::size(px(bar_width), px(height)),
                    },
                    c(TEXT_DISABLED),
                ));
            }
        },
    )
    .w(px(WIDTH))
    .h(px(UNITS_HEIGHT))
}

#[cfg(test)]
mod chart_tests {
    use super::*;

    fn analysis() -> ExchangeAnalysis {
        let start = NaiveDate::from_ymd_opt(2026, 9, 13).unwrap();
        ExchangeAnalysis {
            start_day: start,
            end_day: start + Days::new(6),
            days: Vec::new(),
            historical: false,
            current: Some(Ratio::from_parts(1_000, 1).unwrap()),
            price_hour: Some(1_789_848_000),
            price_source: None,
            pricing_sample: None,
            mean_7d: Some(Ratio::from_parts(10, 1).unwrap()),
            median_7d: Some(Ratio::from_parts(10, 1).unwrap()),
            vs_mean_bps: None,
            vs_median_bps: None,
            trend_3d_bps: None,
            latest_move_bps: None,
            units_recent_3d: None,
            units_previous_3d: None,
            units_change_bps: None,
            bridged_days: 0,
        }
    }

    #[test]
    fn calendar_slots_keep_missing_and_incomplete_days_empty() {
        let start = analysis().start_day;
        let point = DayPoint {
            price: 10.,
            units: 100.,
        };
        let points = [
            (start - Days::new(1), point),
            (start, point),
            (start + Days::new(2), point),
            (start + Days::new(6), point),
            (start + Days::new(7), point),
        ];
        let days = calendar_points(start, points, &[start + Days::new(2)]);
        assert_eq!(
            days,
            [Some(point), None, None, None, None, None, Some(point)]
        );
        let data = ChartData::prepare(&analysis(), &[]);
        assert!(data.mean.is_none());
        assert!(data.median.is_none());
    }

    #[test]
    fn an_extreme_hourly_quote_has_its_own_slot_and_stays_inside_the_price_scale() {
        let mut data = ChartData::prepare(&analysis(), &[]);
        data.days = [Some(DayPoint {
            price: 10.,
            units: 100.,
        }); 7];
        let (low, high) = data.price_range().unwrap();
        assert!(low < 10. && high > 1_000.);
        assert_eq!(data.days.len(), 7);
        assert_eq!(data.latest, Some(1_000.));
        assert_eq!(data.daily_width(), DAILY_WIDTH_WITH_LATEST);
    }

    #[test]
    fn historical_views_and_undated_quotes_never_draw_an_hourly_point() {
        let mut value = analysis();
        value.historical = true;
        let historical = ChartData::prepare(&value, &[]);
        assert!(historical.latest.is_none());
        assert_eq!(historical.daily_width(), WIDTH);
        value.historical = false;
        value.price_hour = None;
        assert!(ChartData::prepare(&value, &[]).latest.is_none());
    }
}
