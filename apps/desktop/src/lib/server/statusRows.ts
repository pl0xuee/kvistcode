// The About page's Server card, as label/value rows: pure, so it is tested without a server.

import { pluralize, relativeTimeLong } from "@/lib/format";
import type { ServerStatus } from "./status";

export interface StatusRow {
  label: string;
  value: string;
  /** Worth a second look (an update waiting for a restart). */
  note?: boolean;
}

/** "3 days", "5 hours", "12 minutes", "under a minute". */
export function uptimeText(secs: number): string {
  if (secs < 60) return "under a minute";
  const mins = Math.floor(secs / 60);
  if (mins < 60) return pluralize(mins, "minute");
  const hours = Math.floor(mins / 60);
  if (hours < 48) return pluralize(hours, "hour");
  return pluralize(Math.floor(hours / 24), "day");
}

export function serverStatusRows(s: ServerStatus, now = Date.now()): StatusRow[] {
  const rows: StatusRow[] = [];
  rows.push({
    label: "Reached through",
    value: `${s.mode}${s.tailscale ? ` (${s.tailscale})` : ""}${s.address ? ` · ${s.address}` : ""}`,
  });
  if (s.uptimeSecs != null) {
    const why = s.lastRestart ? ` (${s.lastRestart})` : "";
    rows.push({ label: "Running for", value: `${uptimeText(s.uptimeSecs)}${why}` });
  }
  rows.push({ label: "Updates", value: updatesText(s, now), note: !!s.updateWaiting });
  rows.push({
    label: "Paired devices",
    value:
      s.fullDevices + s.phoneDevices === 0
        ? "None"
        : `${s.fullDevices} with full access, ${s.phoneDevices} with phone access`,
  });
  rows.push({
    label: "Agents",
    value: `${s.agentsWorking} working, ${s.agentsWaiting} waiting for you`,
  });
  return rows;
}

function updatesText(s: ServerStatus, now: number): string {
  if (s.updateWaiting) return `${s.updateWaiting} is installed and starts with the next restart`;
  if (s.updateAvailable) return `${s.updateAvailable} is out`;
  if (s.autoUpdate === null) return "Off";
  const checked = s.lastCheck ? `, last checked ${relativeTimeLong(s.lastCheck, now)}` : "";
  return `${s.autoUpdate ? "Automatic" : "Manual"}${checked}`;
}
