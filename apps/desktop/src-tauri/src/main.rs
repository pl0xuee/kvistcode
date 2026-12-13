// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `kvistcode filter-output` (tidies shell output) and `kvistcode helper-model <model> [effort]
    // [live file]` (holds Claude's helpers to the helper model): hooks Claude Code runs. Handled
    // before anything else starts: no window, no database.
    if let Some(code) = kvistcode_core::token_saver::run_hook_from_args(std::env::args().skip(1)) {
        std::process::exit(code);
    }
    kvistcode_desktop_lib::run();
}
