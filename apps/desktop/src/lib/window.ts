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

/**
 * Folder picker via the dialog plugin. Served by kvistcode-server: a browser of the server's
 * folders (components/server/FolderBrowser.tsx). The browser mock prompts for a path.
 */
export async function pickFolder(defaultPath?: string): Promise<string | null> {
  if (host === "server") {
    const { browseServerFolder } = await import("@/components/server/FolderBrowser");
    return browseServerFolder(defaultPath);
  }
  if (!isTauri()) {
    const v = window.prompt("Project folder (browser mock)", defaultPath ?? "/home/sam/Projects/new-project");
    return v?.trim() || null;
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const res = await open({ directory: true, multiple: false, defaultPath });
  return typeof res === "string" ? res : null;
}
