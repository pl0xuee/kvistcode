// Generated from scripts/web_commands/*.tsv by `python3 scripts/web_commands.py`; do not edit.
// scripts/check_contract.py fails when it is out of date.

/** Commands that stay in the desktop app, with the reason shown on their greyed-out controls. */
export const DESKTOP_ONLY_REASONS: Readonly<Record<string, string>> = {
  check_for_update: "The server updates itself (kvistcode-server --update).",
  detect_editors: "Opening files in an editor works in the desktop app only.",
  install_update: "The server updates itself (kvistcode-server --update).",
  open_in_editor: "Opening files in an editor works in the desktop app only.",
  set_interface_zoom: "Use your browser's zoom instead.",
  set_needs_you_count: "The tray badge belongs to the desktop app.",
  set_window_title: "Window titles belong to the desktop app.",
};
