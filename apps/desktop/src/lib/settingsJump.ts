// Opening a Settings search result from outside Settings (the command palette): its page, its
// Projects tab, and the row its anchor marks. Inside Settings, the view's own search does this.
import { useToolkit } from "@/store/toolkit";
import { useUi } from "@/store/ui";
import type { SettingsEntry } from "./settingsPages";

/** How many frames to wait for the page to show (its code may still be loading) before giving up on the row. */
const WAIT_FRAMES = 60;

export function openSettingsEntry(e: SettingsEntry) {
  if (e.tab) useToolkit.getState().setTab(e.tab);
  useUi.getState().openSettings(e.page);
  const anchor = e.anchor;
  if (!anchor) return;
  let frames = 0;
  const find = () => {
    const el = document.querySelector<HTMLElement>(`[data-settings-anchor="${anchor}"]`);
    // One frame later: a page that just opened is first scrolled to its top by the view.
    if (el) requestAnimationFrame(() => el.isConnected && el.scrollIntoView({ block: "start" }));
    else if (++frames < WAIT_FRAMES) requestAnimationFrame(find);
  };
  requestAnimationFrame(find);
}
