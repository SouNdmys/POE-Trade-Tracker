//! The pages the shell draws.
//!
//! Each is a module of `impl AppShell` methods rather than a type of its own:
//! a page reads most of the shell's state and writes some of it, so a
//! separate view would spend its whole existence proxying.

pub(super) mod analytics;
pub(super) mod calibrate;
pub(super) mod convert;
pub(super) mod exchange;
#[cfg(windows)]
pub(super) mod exchange_analysis;
#[cfg(windows)]
mod exchange_analysis_chart;
pub(super) mod history;
pub(super) mod monitor;
pub mod opportunities;
pub(super) mod season;
pub(super) mod settings;
pub(super) mod tuning;
pub(super) mod watchlist;
