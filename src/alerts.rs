//! Alerts. Filled in by the alert rules module; called by the worker after each envelope.

use crate::app::App;
use crate::db::ProjectRow;
use crate::process::Report;

pub async fn on_report(_app: &App, _project: &ProjectRow, _report: &Report) -> anyhow::Result<()> {
    Ok(())
}
