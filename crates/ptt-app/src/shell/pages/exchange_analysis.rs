//! The same exchange data, with a short reference window and explicit shortlist reasons.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Sizable, Size, StyledExt as _, input::Input};
use ptt_runtime::domain::{
    ExchangePriceSource, StockCheckState, StockSignal, StockUse, stock_assessment, stock_signal,
};
use ptt_runtime::reports::{ExchangeModel, ExchangeRow};

use super::exchange::{compact_amount, ratio_text, signed_percent};
use crate::shell::AppShell;
use crate::state::PageData;
use crate::theme::*;
use crate::ui::{LedgerButton, button, kv_row, mono, panel, scrollable};

fn change(value: Option<i64>) -> String {
    value.map_or_else(|| "–".into(), signed_percent)
}

fn price(value: Option<&ptt_trade_domain::Ratio>) -> String {
    value.map_or_else(|| "–".into(), ratio_text)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnalysisOrder {
    Discount,
    Trend,
}

fn update_filters(
    exchange: &mut ptt_settings::ExchangeTuning,
    anchor: String,
    values: &[String],
    order: AnalysisOrder,
) -> bool {
    let discount = values[1]
        .parse::<u32>()
        .ok()
        .filter(|value| (1..=90).contains(value));
    let units = values[2].parse::<u64>().ok();
    if (!values[0].is_empty() && ptt_runtime::exchange_stock::stock_minimum(&values[0]).is_none())
        || (order == AnalysisOrder::Discount && (discount.is_none() || units.is_none()))
    {
        return false;
    }
    exchange
        .analysis_min_prices
        .insert(anchor, values[0].clone());
    if order == AnalysisOrder::Discount {
        exchange.analysis_discount_bps = discount.unwrap() * 100;
        exchange.analysis_min_daily_units = units.unwrap();
    }
    true
}

fn ranked_rows<'a>(
    mut rows: Vec<&'a ExchangeRow>,
    order: AnalysisOrder,
    candidates_only: bool,
    thresholds: &ptt_runtime::domain::StockThresholds,
    complete_days: u8,
    now: i64,
) -> Vec<&'a ExchangeRow> {
    let signal = |row: &ExchangeRow| {
        row.analysis
            .as_ref()
            .map_or(StockSignal::MissingData, |analysis| {
                stock_signal(analysis, row.stock_use, thresholds, complete_days, now)
            })
    };
    if order == AnalysisOrder::Discount && candidates_only {
        rows.retain(|row| signal(row) == StockSignal::Observe);
    }
    rows.sort_by(|left, right| {
        let metric = |row: &ExchangeRow| {
            row.analysis.as_ref().and_then(|analysis| match order {
                AnalysisOrder::Discount => analysis.vs_mean_bps,
                AnalysisOrder::Trend => analysis.trend_3d_bps,
            })
        };
        match order {
            AnalysisOrder::Discount => (signal(left), metric(left).unwrap_or(i64::MAX))
                .cmp(&(signal(right), metric(right).unwrap_or(i64::MAX))),
            AnalysisOrder::Trend => metric(right).cmp(&metric(left)),
        }
        .then_with(|| left.asset_id.cmp(&right.asset_id))
    });
    rows
}

impl AppShell {
    pub(crate) fn sync_exchange_analysis_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PageData::Exchange(model) = &self.report else {
            return;
        };
        let key = (
            self.settings.active_profile.game,
            model.anchor_asset_id.to_string(),
        );
        if self.exchange_analysis_synced.as_ref() == Some(&key) {
            return;
        }
        let tuning = self.settings_tuning();
        let values = [
            tuning
                .exchange
                .analysis_min_prices
                .get(&key.1)
                .cloned()
                .unwrap_or_default(),
            (tuning.exchange.analysis_discount_bps.clamp(100, 9_000) / 100).to_string(),
            tuning.exchange.analysis_min_daily_units.to_string(),
        ];
        for (input, value) in self.exchange_analysis_inputs.iter().zip(values) {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.exchange_analysis_synced = Some(key);
        self.exchange_analysis_invalid = false;
    }

    fn apply_stock_filters(&mut self, cx: &mut Context<Self>) {
        let Some((game, anchor)) = self.exchange_analysis_synced.clone() else {
            return;
        };
        let values: Vec<_> = self
            .exchange_analysis_inputs
            .iter()
            .map(|input| input.read(cx).value().trim().to_owned())
            .collect();
        let mut settings = self.settings.clone();
        if !update_filters(
            &mut settings.market_tuning_mut(game).exchange,
            anchor,
            &values,
            self.exchange_analysis_order,
        ) {
            self.exchange_analysis_invalid = true;
            cx.notify();
            return;
        }
        match self.settings_store.save(&settings) {
            Ok(()) => {
                self.settings = settings;
                self.exchange_analysis_invalid = false;
                self.exchange_selected = None;
                self.report_stale = true;
            }
            Err(error) => self.push_log(format!("settings save failed: {error}")),
        }
        cx.notify();
    }

    /// Search, purpose and price are applied before categories count or the 200-row cap.
    fn exchange_stock_base_rows<'a>(
        &self,
        model: &'a ExchangeModel,
        cx: &Context<Self>,
    ) -> Vec<&'a ExchangeRow> {
        let query =
            crate::names::exchange_query(self.exchange_search_input.read(cx).value().as_ref());
        let search = crate::names::exchange_search(self.settings.active_profile.game);
        let thresholds = ptt_runtime::exchange_stock::stock_thresholds(
            &self.settings_tuning(),
            &model.anchor_asset_id,
        );
        model
            .rows
            .iter()
            .filter(|row| row.analysis.is_some())
            .filter(|row| search.matches(row.asset_id.as_str(), &query))
            .filter(|row| {
                !self.exchange_favorites_only || self.exchange_is_favorite(row.asset_id.as_str())
            })
            .filter(|row| !self.exchange_stock_only || row.stock_use != StockUse::Other)
            .filter(|row| {
                thresholds.minimum_price.as_ref().is_none_or(|minimum| {
                    row.analysis
                        .as_ref()
                        .and_then(|analysis| analysis.current.as_ref())
                        .is_some_and(|value| value.compare_value(minimum).is_ge())
                })
            })
            .collect()
    }

    pub(super) fn exchange_stock_rows<'a>(
        &self,
        model: &'a ExchangeModel,
        cx: &Context<Self>,
    ) -> Vec<&'a ExchangeRow> {
        ranked_rows(
            self.exchange_stock_base_rows(model, cx),
            self.exchange_analysis_order,
            self.exchange_candidates_only,
            &ptt_runtime::exchange_stock::stock_thresholds(
                &self.settings_tuning(),
                &model.anchor_asset_id,
            ),
            model.analysis_complete_days,
            chrono::Utc::now().timestamp().div_euclid(3600) * 3600 - 3600,
        )
    }

    pub(super) fn render_exchange_analysis(
        &self,
        model: &ExchangeModel,
        head: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.text();
        let thresholds = ptt_runtime::exchange_stock::stock_thresholds(
            &self.settings_tuning(),
            &model.anchor_asset_id,
        );
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 - 3600;
        let signal = |row: &ExchangeRow| {
            row.analysis
                .as_ref()
                .map_or(StockSignal::MissingData, |analysis| {
                    stock_signal(
                        analysis,
                        row.stock_use,
                        &thresholds,
                        model.analysis_complete_days,
                        now,
                    )
                })
        };
        let mut rows = self.exchange_stock_rows(model, cx);
        rows.retain(|row| {
            self.exchange_category
                .is_none_or(|category| row.category == category)
        });
        let base_rows: Vec<_> = self
            .exchange_stock_base_rows(model, cx)
            .into_iter()
            .filter(|row| {
                self.exchange_category
                    .is_none_or(|category| row.category == category)
            })
            .collect();
        let candidate_count = base_rows
            .iter()
            .filter(|row| signal(row) == StockSignal::Observe)
            .count();
        let selected = rows
            .iter()
            .find(|row| self.exchange_selected.as_deref() == Some(row.asset_id.as_str()))
            .copied();
        let query =
            crate::names::exchange_query(self.exchange_search_input.read(cx).value().as_ref());
        let mut list = div().flex().flex_col();
        if rows.is_empty() {
            list = list.child(
                mono(text.analysis_empty)
                    .px_3()
                    .py_3()
                    .text_size(fs(FS_11_5))
                    .text_color(c(TEXT_META)),
            );
            if !base_rows.is_empty() {
                let mut reasons = std::collections::BTreeMap::new();
                for row in &base_rows {
                    *reasons.entry(signal(row)).or_insert(0usize) += 1;
                }
                for (reason, count) in reasons {
                    list = list.child(
                        mono(format!(
                            "{} · {count}",
                            crate::i18n::stock_signal(text, reason)
                        ))
                        .px_3()
                        .py_1()
                        .text_size(fs(FS_10_5))
                        .text_color(c(TEXT_META)),
                    );
                }
            }
        }
        for row in rows.iter().take(200) {
            let Some(analysis) = &row.analysis else {
                continue;
            };
            let id = row.asset_id.to_string();
            let assessment = signal(row);
            let quality_warning = matches!(
                assessment,
                StockSignal::ThinPricing
                    | StockSignal::Converted
                    | StockSignal::Stale
                    | StockSignal::MissingData
            );
            let badge_is_signal =
                self.exchange_analysis_order == AnalysisOrder::Discount || quality_warning;
            let tone = match assessment {
                _ if !badge_is_signal => TEXT_META,
                StockSignal::Observe => ACCENT_TEXT,
                StockSignal::StillFalling | StockSignal::Stale => DANGER_TEXT,
                _ => TEXT_META,
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("stock-{id}")))
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(c(HAIRLINE_SOFT))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(HOVER)))
                    .when(
                        self.exchange_selected.as_deref() == Some(id.as_str()),
                        |line| line.bg(c(SELECTED)),
                    )
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.exchange_asset_label(&id))
                                    .text_size(fs(FS_11_5))
                                    .text_color(c(TEXT_DATA)),
                            )
                            .child(
                                mono(price(analysis.current.as_ref()))
                                    .text_size(fs(FS_11_5))
                                    .text_color(c(TEXT_DATA)),
                            )
                            .child(
                                mono(if badge_is_signal {
                                    crate::i18n::stock_signal(text, assessment)
                                } else {
                                    crate::i18n::stock_use(text, row.stock_use)
                                })
                                .text_size(fs(FS_10_5))
                                .text_color(c(tone)),
                            ),
                    )
                    .child(
                        mono(format!(
                            "{} {} · {} {} · {} {}",
                            text.analysis_vs_mean,
                            change(analysis.vs_mean_bps),
                            text.analysis_trend,
                            change(analysis.trend_3d_bps),
                            text.analysis_units_change,
                            change(analysis.units_change_bps)
                        ))
                        .text_size(fs(FS_10_5))
                        .text_color(c(TEXT_META)),
                    )
                    .child(
                        mono(ptt_runtime::exchange_stock::analysis_summary(
                            analysis,
                            self.language(),
                            &self.display_name(model.anchor_asset_id.as_str()),
                        ))
                        .text_size(fs(FS_10_5))
                        .text_color(c(TEXT_META)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.exchange_selected = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        let mut controls = div()
            .px_3()
            .pb_2()
            .h_flex()
            .flex_wrap()
            .items_center()
            .gap_2();
        let anchor = self.display_name(model.anchor_asset_id.as_str());
        for (index, label) in [
            format!("{} ({anchor})", text.analysis_price_floor),
            text.analysis_discount.into(),
            text.analysis_units_floor.into(),
        ]
        .into_iter()
        .enumerate()
        {
            if self.exchange_analysis_order == AnalysisOrder::Trend && index > 0 {
                continue;
            }
            controls = controls.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_none()
                    .child(mono(label).text_size(fs(FS_10_5)).text_color(c(TEXT_META)))
                    .child(div().w(px(65.)).child(
                        Input::new(&self.exchange_analysis_inputs[index]).with_size(Size::Small),
                    )),
            );
        }
        controls = controls
            .child(
                button(
                    "stock-apply",
                    LedgerButton::Secondary,
                    text.analysis_apply,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.apply_stock_filters(cx))),
            )
            .child(
                button(
                    "stock-purpose",
                    LedgerButton::Quiet,
                    if self.exchange_stock_only {
                        text.analysis_scope_craft
                    } else {
                        text.analysis_scope_all
                    },
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.exchange_stock_only = !this.exchange_stock_only;
                    this.exchange_selected = None;
                    cx.notify();
                })),
            )
            .when(
                self.exchange_analysis_order == AnalysisOrder::Discount,
                |controls| {
                    controls.child(
                        button(
                            "stock-candidates",
                            LedgerButton::Quiet,
                            if self.exchange_candidates_only {
                                text.analysis_candidates_only
                            } else {
                                text.analysis_all_signals
                            },
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.exchange_candidates_only = !this.exchange_candidates_only;
                            this.exchange_selected = None;
                            cx.notify();
                        })),
                    )
                },
            );
        let mut view_tabs = div().px_3().pb_2().h_flex().gap_2();
        for (order, label) in [
            (AnalysisOrder::Discount, text.analysis_order_discount),
            (AnalysisOrder::Trend, text.analysis_order_trend),
        ] {
            view_tabs = view_tabs.child(
                button(
                    SharedString::from(format!("stock-order-{order:?}")),
                    if self.exchange_analysis_order == order {
                        LedgerButton::Secondary
                    } else {
                        LedgerButton::Quiet
                    },
                    label,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.exchange_analysis_order = order;
                    this.exchange_selected = None;
                    cx.notify();
                })),
            );
        }
        let mut context = div().px_3().pb_2().flex().flex_col().gap_1();
        context = context.child(
            mono(if self.exchange_analysis_order == AnalysisOrder::Discount {
                ptt_runtime::report_text::fill(
                    text.analysis_candidate_count,
                    &[&candidate_count.to_string(), &base_rows.len().to_string()],
                )
            } else {
                text.analysis_trend_note.to_owned()
            })
            .text_size(fs(FS_10_5))
            .text_color(c(TEXT_META)),
        );
        if let Some(end) = model.analysis_end_day {
            context = context.child(
                mono(ptt_runtime::report_text::fill(
                    text.analysis_window,
                    &[
                        &(end - chrono::Days::new(6)).to_string(),
                        &end.to_string(),
                        &model.analysis_complete_days.to_string(),
                    ],
                ))
                .text_size(fs(FS_10_5))
                .text_color(c(TEXT_META)),
            );
        }
        if self.exchange_analysis_invalid {
            context = context.child(
                mono(text.analysis_invalid)
                    .text_size(fs(FS_10_5))
                    .text_color(c(DANGER_TEXT)),
            );
        } else if thresholds.minimum_price.is_none() {
            context = context.child(
                mono(text.analysis_floor_missing)
                    .text_size(fs(FS_10_5))
                    .text_color(c(ACCENT_TEXT)),
            );
        }
        if !model.analysis_missing_days.is_empty() {
            context = context.child(
                mono(ptt_runtime::report_text::fill(
                    text.analysis_incomplete,
                    &[&model
                        .analysis_missing_days
                        .iter()
                        .map(|day| day.format("%m-%d").to_string())
                        .collect::<Vec<_>>()
                        .join(", ")],
                ))
                .text_size(fs(FS_10_5))
                .text_color(c(DANGER_TEXT)),
            );
        }
        if !model.historical && model.hours_behind > 6 {
            context = context.child(
                mono(text.analysis_stale_note)
                    .text_size(fs(FS_10_5))
                    .text_color(c(DANGER_TEXT)),
            );
        }
        context = context.child(
            mono(text.analysis_note)
                .text_size(fs(FS_10_5))
                .text_color(c(TEXT_META)),
        );
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .gap_3()
            .p_3()
            .overflow_hidden()
            .child(
                panel()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(head)
                    .child(self.exchange_search_row(cx))
                    .child(view_tabs)
                    .child(controls)
                    .child(self.exchange_category_row(model, &query, cx))
                    .child(context)
                    .child(scrollable(list, "exchange-stock-rows")),
            )
            .child(self.exchange_stock_detail(selected, model, cx))
    }

    fn exchange_stock_detail(
        &self,
        row: Option<&ExchangeRow>,
        model: &ExchangeModel,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(row) = row else {
            return div().w(px(0.)).flex_none();
        };
        let Some(analysis) = &row.analysis else {
            return div().w(px(0.)).flex_none();
        };
        let text = self.text();
        let thresholds = ptt_runtime::exchange_stock::stock_thresholds(
            &self.settings_tuning(),
            &model.anchor_asset_id,
        );
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 - 3600;
        let assessment = stock_assessment(
            analysis,
            row.stock_use,
            &thresholds,
            model.analysis_complete_days,
            now,
        );
        let source = |source: &ExchangePriceSource| match source {
            ExchangePriceSource::Direct => text.analysis_direct.to_owned(),
            ExchangePriceSource::Via(asset) => ptt_runtime::report_text::fill(
                text.analysis_via,
                &[&self.display_name(asset.as_str())],
            ),
        };
        let price_time = if analysis.historical {
            ptt_runtime::report_text::fill(
                text.analysis_historical_price,
                &[&analysis.end_day.to_string()],
            )
        } else {
            analysis
                .price_hour
                .and_then(|hour| chrono::DateTime::from_timestamp(hour, 0))
                .map_or_else(
                    || "–".into(),
                    |date| date.format("%m-%d %H:00 UTC").to_string(),
                )
        };
        let mut body = div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                mono(crate::i18n::stock_signal(text, assessment.signal))
                    .text_size(fs(FS_11_5))
                    .text_color(c(ACCENT_TEXT)),
            )
            .child(kv_row(
                text.analysis_use,
                crate::i18n::stock_use(text, row.stock_use),
            ))
            .child(kv_row(
                text.exchange_col_value,
                &format!(
                    "{} {}",
                    price(analysis.current.as_ref()),
                    self.display_name(model.anchor_asset_id.as_str())
                ),
            ))
            .child(kv_row(text.analysis_price_time, &price_time))
            .child(super::exchange_analysis_chart::render(
                analysis,
                &model.analysis_missing_days,
                text,
            ))
            .child(kv_row(
                text.analysis_pricing_units,
                &analysis
                    .pricing_sample
                    .map_or_else(|| "–".into(), |sample| sample.units.to_string()),
            ))
            .child(kv_row(
                text.analysis_pricing_anchor,
                &analysis.pricing_sample.map_or_else(
                    || "–".into(),
                    |sample| {
                        format!(
                            "{} {}",
                            sample.anchor_units,
                            self.display_name(model.anchor_asset_id.as_str())
                        )
                    },
                ),
            ))
            .child(kv_row(
                text.analysis_source,
                &analysis
                    .price_source
                    .as_ref()
                    .map_or_else(|| "–".into(), source),
            ))
            .child(kv_row(text.analysis_vs_mean, &change(analysis.vs_mean_bps)))
            .child(kv_row(
                text.analysis_vs_median,
                &change(analysis.vs_median_bps),
            ))
            .child(kv_row(text.analysis_trend, &change(analysis.trend_3d_bps)))
            .child(kv_row(
                text.analysis_latest_move,
                &change(analysis.latest_move_bps),
            ))
            .child(kv_row(
                text.analysis_recent_units,
                &analysis.units_recent_3d.map_or_else(
                    || "–".into(),
                    |units| compact_amount(units, self.language()),
                ),
            ))
            .child(kv_row(
                text.analysis_previous_units,
                &analysis.units_previous_3d.map_or_else(
                    || "–".into(),
                    |units| compact_amount(units, self.language()),
                ),
            ))
            .child(kv_row(
                text.analysis_units_change,
                &change(analysis.units_change_bps),
            ))
            .child(kv_row(
                text.analysis_evidence,
                &format!("{}/7 · {}", analysis.days.len(), analysis.bridged_days),
            ))
            .child(
                mono(text.analysis_daily_samples)
                    .text_size(fs(FS_10_5))
                    .text_color(c(TEXT_META)),
            );
        for offset in 0..7 {
            let day = analysis.start_day + chrono::Days::new(offset);
            let line = analysis
                .days
                .iter()
                .find(|point| point.day == day)
                .map_or_else(
                    || text.analysis_check_missing.into(),
                    |point| {
                        format!(
                            "{} · {} / {} · {}",
                            ratio_text(&point.value),
                            compact_amount(point.units, self.language()),
                            point.pricing_sample.map_or_else(
                                || "–".into(),
                                |sample| ptt_runtime::report_text::compact_units(
                                    sample.units,
                                    self.language()
                                )
                            ),
                            source(&point.source)
                        )
                    },
                );
            let line = if model.analysis_missing_days.contains(&day) {
                format!("{} · {line}", text.analysis_check_missing)
            } else {
                line
            };
            body = body.child(kv_row(&day.format("%m-%d").to_string(), &line));
        }
        body = body.child(
            mono(text.analysis_checks)
                .text_size(fs(FS_11_5))
                .text_color(c(TEXT_DATA)),
        );
        for check in ptt_runtime::exchange_stock::assessment_details(
            &assessment,
            self.language(),
            &self.display_name(model.anchor_asset_id.as_str()),
        ) {
            let (status, tone) = match check.state {
                StockCheckState::Met => (text.analysis_check_met, ACCENT_TEXT),
                StockCheckState::Unmet => (text.analysis_check_unmet, DANGER_TEXT),
                StockCheckState::Missing => (text.analysis_check_missing, TEXT_META),
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pb_2()
                    .child(
                        mono(format!("{} · {}", check.label, status))
                            .text_size(fs(FS_10_5))
                            .text_color(c(tone)),
                    )
                    .child(
                        mono(check.detail)
                            .text_size(fs(FS_10_5))
                            .text_color(c(TEXT_META)),
                    ),
            );
        }
        self.exchange_detail_panel(row.asset_id.as_str(), cx)
            .min_h(px(0.))
            .child(scrollable(body, "exchange-stock-detail"))
    }
}

#[cfg(test)]
mod analysis_view_tests {
    use super::*;

    #[test]
    fn a_hidden_discount_draft_cannot_block_applying_the_trend_price_floor() {
        let mut tuning = ptt_settings::ExchangeTuning::default();
        let before = (
            tuning.analysis_discount_bps,
            tuning.analysis_min_daily_units,
        );
        let values = ["2".to_owned(), "".to_owned(), "unfinished".to_owned()];
        assert!(update_filters(
            &mut tuning,
            "divine-orb".into(),
            &values,
            AnalysisOrder::Trend
        ));
        assert_eq!(tuning.analysis_min_prices["divine-orb"], "2");
        assert_eq!(
            (
                tuning.analysis_discount_bps,
                tuning.analysis_min_daily_units
            ),
            before
        );
        assert!(!update_filters(
            &mut tuning,
            "divine-orb".into(),
            &values,
            AnalysisOrder::Discount
        ));
    }

    fn row(id: &str) -> ExchangeRow {
        let mut tuning = ptt_settings::MarketTuning {
            anchor_asset: Some("divine-orb".into()),
            ..Default::default()
        };
        tuning.exchange.as_of_day = "2026-09-19".into();
        let days: Vec<_> = (13..=19)
            .map(|day| ptt_storage::ExchangeDayMarketRow {
                utc_day: format!("2026-09-{day}"),
                asset_a: "Metadata/Items/Currency/CurrencyModValues".into(),
                asset_b: "Metadata/Items/Currency/CurrencyAddModToMagic".into(),
                volume_a: if day < 17 { 1000 } else { 800 },
                volume_b: 100,
                hours_covered: 24,
            })
            .collect();
        let mut row = ptt_runtime::reports::exchange_model(
            &days,
            &[],
            "test",
            ptt_core::Game::Poe2,
            &tuning,
            None,
        )
        .unwrap()
        .rows
        .remove(0);
        row.asset_id = ptt_trade_domain::MarketAssetId::try_new(id).unwrap();
        row.stock_use = StockUse::Settlement;
        row
    }

    #[test]
    fn trend_view_keeps_rising_and_thin_assets_even_after_candidates_only_was_selected() {
        let cheap = row("cheap");
        let mut rising = row("rising");
        let data = rising.analysis.as_mut().unwrap();
        data.vs_mean_bps = Some(1000);
        data.vs_median_bps = Some(1000);
        data.trend_3d_bps = Some(500);
        let mut thin = row("thin");
        let data = thin.analysis.as_mut().unwrap();
        data.trend_3d_bps = Some(1000);
        data.pricing_sample.as_mut().unwrap().units = 1;
        data.units_recent_3d = Some(3);
        let mut missing = row("missing");
        missing.analysis.as_mut().unwrap().trend_3d_bps = None;
        let thresholds = ptt_runtime::domain::StockThresholds {
            minimum_price: Some(ptt_trade_domain::Ratio::from_parts(1, 1).unwrap()),
            discount_bps: 1000,
            minimum_daily_units: 100,
        };
        let all = vec![&cheap, &rising, &thin, &missing];
        let discounts = ranked_rows(
            all.clone(),
            AnalysisOrder::Discount,
            true,
            &thresholds,
            7,
            0,
        );
        assert_eq!(
            discounts
                .iter()
                .map(|row| row.asset_id.as_str())
                .collect::<Vec<_>>(),
            vec!["cheap"]
        );
        let trends = ranked_rows(all, AnalysisOrder::Trend, true, &thresholds, 7, 0);
        assert_eq!(
            trends
                .iter()
                .map(|row| row.asset_id.as_str())
                .collect::<Vec<_>>(),
            vec!["thin", "rising", "cheap", "missing"]
        );
    }
}
