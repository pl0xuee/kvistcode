// Generated from scripts/web_commands/*.tsv by `python3 scripts/web_commands.py`; do not edit.
// scripts/check_contract.py fails when it is out of date.

/** Commands that stay in the desktop app, with the reason shown on their greyed-out controls. */
export const DESKTOP_ONLY_REASONS: Readonly<Record<string, string>> = {
  detect_editors: "Opening files in an editor works in the desktop app only. Use the Files tab here.",
  open_in_editor: "Opening files in an editor works in the desktop app only. Use the Files tab here.",
  set_interface_zoom: "Use your browser's zoom instead (Ctrl or Cmd and + or -).",
};
