//! Spending limits: the Usage view reads today's spend from here, and a "Needs you"
//! item for a held agent is answered here. The limits themselves are settings; the
//! alerts and holding live in `kvistcode_core::budget`.

use kvistcode_core::budget::{BudgetChoice, BudgetStatus};
use kvistcode_core::{Core, Settings, UsageRow};
use tauri::State;

/// Today's spend (since local midnight) against the daily limits.
#[tauri::command]
pub fn budget_status(core: State<'_, Core>) -> BudgetStatus {
    kvistcode_remote::commands::agents::budget_status(&core)
}

/// Spend per day from the usage ledger, for the last `days` days (None or 0: all of it).
#[tauri::command]
pub async fn usage_history(
    core: State<'_, Core>,
    days: Option<u32>,
) -> Result<Vec<UsageRow>, String> {
    kvistcode_remote::commands::agents::usage_history(&core, days)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// Answers an agent held at a spending limit: raise the limit that was hit, continue
/// for one more turn, or stop. Returns the settings (a raised project or daily limit
/// is stored there).
#[tauri::command]
pub async fn budget_resolve(
    core: State<'_, Core>,
    agent_id: String,
    choice: BudgetChoice,
) -> Result<Settings, String> {
    kvistcode_remote::commands::agents::budget_resolve(&core, &agent_id, choice)
        .await
        .map_err(|e| format!("{e:#}"))
}
