// The desktop app's update pill and Settings → Updates, for the server's own updater
// (`/api/server-update`, the one the phone app's Settings uses): check, install, then wait for
// the server to restart into the new version and reload the page. A server that restarted into
// a new version by itself (automatic updates) reloads the page too.

import { useSyncExternalStore } from "react";
import { useApp } from "@/store/app";
import type { UpdateInfo } from "@/lib/types";
import { getJson, ServerError } from "../auth";
import { browserCommand, onServerReady, onServerResync, serverConfig, serverRestarting } from "../transport";

export type UpdatePhase = "idle" | "checking" | "downloading" | "waiting" | "restarting";

export interface ServerUpdateStatus {
  current: string;
  latest: { version: string; notes: string; url: string } | null;
  installed: string | null;
  checkedAt: number | null;
  phase: UpdatePhase;
  waitingOn: number;
  error: string | null;
  canInstall: boolean;
  reason: string | null;
  auto: boolean;
}

/** The status as the desktop UI's `UpdateInfo`; null when there is nothing newer. */
export function updateInfo(s: ServerUpdateStatus): UpdateInfo | null {
  if (!s.latest) return null;
  return {
    currentVersion: s.current,
    version: s.latest.version,
    notes: s.latest.notes || null,
    date: null,
    url: s.latest.url,
    canInstall: s.canInstall,
  };
}

let status: ServerUpdateStatus | null = null;
let fetchedAt = 0;
/** The version this page was loaded against: a different one after a reconnect means reload. */
let loadedWith: string | null = null;
const listeners = new Set<() => void>();

function setStatus(next: ServerUpdateStatus | null) {
  status = next;
  fetchedAt = Date.now();
  for (const cb of [...listeners]) cb();
}

/** The server's update status (null until read, or when the server has no updater). */
export function useServerUpdate(): ServerUpdateStatus | null {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    () => status,
  );
}

const NO_UPDATER = "Updates are handled by the desktop app.";

async function request(method: "GET" | "POST", path: string, body?: unknown): Promise<ServerUpdateStatus> {
  const c = serverConfig();
  if (!c) throw "Not connected to the Kvistcode server.";
  if (method === "GET") {
    try {
      return (await getJson(path, c.token)) as ServerUpdateStatus;
    } catch (e) {
      throw e instanceof ServerError && e.status === 404 ? NO_UPDATER : e instanceof Error ? e.message : String(e);
    }
  }
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      headers: { Authorization: `Bearer ${c.token}`, Accept: "application/json", "Content-Type": "application/json" },
      body: JSON.stringify(body ?? {}),
      cache: "no-store",
      credentials: "omit",
    });
  } catch {
    throw "Can't reach the Kvistcode server.";
  }
  const text = await res.text().catch(() => "");
  let v: unknown = null;
  try {
    v = text ? JSON.parse(text) : null;
  } catch {
    // not JSON
  }
  if (!res.ok) {
    const msg = (v as { error?: unknown } | null)?.error;
    throw typeof msg === "string" ? msg : res.status === 404 ? NO_UPDATER : `Request failed (${res.status})`;
  }
  return v as ServerUpdateStatus;
}

/** What the title bar and Settings show for `s`: the pill, and progress while it installs. */
function show(s: ServerUpdateStatus) {
  const info = updateInfo(s);
  const app = useApp.getState();
  if (info && app.update?.version !== info.version) app.setUpdate(info);
  const installing = s.phase === "downloading" || s.phase === "waiting" || s.phase === "restarting";
  if (installing && !app.updateProgress) useApp.setState({ updateProgress: { downloaded: 0, total: null } });
  if (s.phase === "restarting") serverRestarting();
}

function hidden() {
  return typeof document !== "undefined" && document.hidden;
}

/** Waits `ms`, and then until the tab is visible: no requests while nobody looks. */
function nap(ms: number): Promise<void> {
  return new Promise((resolve) =>
    setTimeout(() => {
      if (!hidden()) return resolve();
      document.addEventListener("visibilitychange", function on() {
        if (hidden()) return;
        document.removeEventListener("visibilitychange", on);
        resolve();
      });
    }, ms),
  );
}

async function refresh(): Promise<ServerUpdateStatus | null> {
  try {
    const s = await request("GET", "/api/server-update");
    setStatus(s);
    loadedWith ??= s.current;
    // Back from a restart into another version (an automatic update): load its page.
    if (s.current !== loadedWith && typeof location !== "undefined") location.reload();
    show(s);
    return s;
  } catch (e) {
    if (e === NO_UPDATER) setStatus(null);
    return null;
  }
}

/** Follows a check or an install until it settles (every 1.5 s, only while the tab is visible). */
async function follow(until: (s: ServerUpdateStatus) => boolean, limitMs: number): Promise<ServerUpdateStatus> {
  const end = Date.now() + limitMs;
  for (;;) {
    await nap(1500);
    let s: ServerUpdateStatus;
    try {
      s = await request("GET", "/api/server-update");
    } catch (e) {
      // The server went away mid-install: it is restarting into the new version.
      if (status && status.phase !== "idle" && status.phase !== "checking") {
        serverRestarting();
        return status;
      }
      throw e;
    }
    setStatus(s);
    if (until(s)) return s;
    if (Date.now() > end) throw "The server is taking too long. Try again in a minute.";
  }
}

browserCommand("check_for_update", async () => {
  let s = await request("POST", "/api/server-update/check");
  setStatus(s);
  if (s.phase === "checking") s = await follow((x) => x.phase !== "checking", 60_000);
  if (s.error && !s.latest) throw s.error;
  return updateInfo(s);
});

// The pill's "Install & restart" asked first when agents are working (useGuardedInstall), so this
// restarts without waiting for them, like the desktop app. Resolves once the server restarts.
browserCommand("install_update", async () => {
  let s = await request("POST", "/api/server-update", { now: true });
  setStatus(s);
  if (s.phase !== "restarting") {
    s = await follow((x) => x.phase === "restarting" || x.phase === "idle", 15 * 60_000);
  }
  if (s.phase === "idle") throw s.error ?? "The update didn't install.";
  serverRestarting();
});

/** Read again when the tab is shown after a while (no timers while it is hidden). */
const STALE_MS = 30 * 60_000;

let started = false;
onServerReady(() => {
  if (started || typeof document === "undefined") return;
  started = true;
  void refresh();
  document.addEventListener("visibilitychange", () => {
    if (!hidden() && Date.now() - fetchedAt > STALE_MS) void refresh();
  });
  // After a drop (the server may have restarted into a new version by itself).
  onServerResync(() => void refresh());
});
