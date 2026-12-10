import { isTauri } from "./api";
import { host } from "./host";

/** Window controls; no-ops in the browser mock and when served by kvistcode-server. */
export async function windowAction(action: "minimize" | "toggleMaximize" | "close") {
  if (!isTauri()) return;
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  const w = getCurrentWindow();
  if (action === "minimize") await w.minimize();
  else if (action === "toggleMaximize") await w.toggleMaximize();
  else await w.close();
}

/** Folder picker via the dialog plugin; prompts for a path in a browser (the mock, or a folder on the server). */
export async function pickFolder(defaultPath?: string): Promise<string | null> {
  if (!isTauri()) {
    const v =
      host === "server"
        ? window.prompt("Folder on the server (full path)", defaultPath ?? "")
        : window.prompt("Project folder (browser mock)", defaultPath ?? "/home/sam/Projects/new-project");
    return v?.trim() || null;
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const res = await open({ directory: true, multiple: false, defaultPath });
  return typeof res === "string" ? res : null;
}
