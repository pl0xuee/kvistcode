// Commands and live events over HTTP, for the desktop UI served by kvistcode-server:
//   POST /api/invoke/<command>   the same arguments Tauri's invoke takes, JSON in and out
//   GET  /api/events?ui=desktop  server-sent events, one core event per message
// Bearer token in a header (never a cookie, never the URL).

import { clearPairing, type DeviceLevel } from "./auth";

/** What a call to a command this server doesn't serve rejects with. */
export const NOT_AVAILABLE = "Not available in the web app yet";
export const NEEDS_FULL =
  "This browser was paired with phone access. Pair it with `kvistcode-server --pair --full` for this.";

export interface ServerConfig {
  token: string;
  level: DeviceLevel;
  /** Command name → the device level it needs. */
  commands: Record<string, DeviceLevel>;
}

let config: ServerConfig | null = null;

export function configureServer(next: ServerConfig | null) {
  config = next;
}

export function serverConfig(): ServerConfig | null {
  return config;
}

/** Whether this browser may call `command` here (served, and paired at the level it needs). */
export function canInvoke(command: string): boolean {
  const need = config?.commands[command];
  return need !== undefined && (need === "phone" || config?.level === "full");
}

/** The paired token stopped working: forget it and start over at the pairing screen. */
function unpaired(token: string) {
  clearPairing(token);
  if (typeof location !== "undefined") location.reload();
}

/** Like Tauri's invoke: resolves with the command's result, rejects with a plain message string. */
export async function serverInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const c = config;
  if (!c || !(command in c.commands)) throw NOT_AVAILABLE;
  if (!canInvoke(command)) throw NEEDS_FULL;
  let res: Response;
  try {
    res = await fetch(`/api/invoke/${encodeURIComponent(command)}`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${c.token}`,
        Accept: "application/json",
        "Content-Type": "application/json",
      },
      body: JSON.stringify(args ?? {}),
      cache: "no-store",
      credentials: "omit",
    });
  } catch {
    throw "Can't reach the Kvistcode server.";
  }
  const text = await res.text().catch(() => "");
  if (!res.ok) {
    if (res.status === 401) unpaired(c.token);
    let message: string | null = null;
    try {
      const v = JSON.parse(text) as { error?: unknown };
      if (typeof v.error === "string") message = v.error;
    } catch {
      // not JSON
    }
    throw message ?? `Request failed (${res.status})`;
  }
  if (!text) return null as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    throw "The server sent an answer this page couldn't read.";
  }
}

/** Minimal `text/event-stream` parser: only `data:` fields matter here. */
export class SseParser {
  private buffer = "";
  private data: string[] = [];
  private readonly emit: (data: string) => void;

  constructor(emit: (data: string) => void) {
    this.emit = emit;
  }

  push(chunk: string) {
    this.buffer += chunk;
    let nl: number;
    while ((nl = this.buffer.indexOf("\n")) >= 0) {
      let line = this.buffer.slice(0, nl);
      this.buffer = this.buffer.slice(nl + 1);
      if (line.endsWith("\r")) line = line.slice(0, -1);
      this.line(line);
    }
  }

  private line(line: string) {
    if (line === "") {
      if (this.data.length) {
        const payload = this.data.join("\n");
        this.data = [];
        this.emit(payload);
      }
      return;
    }
    if (line.startsWith(":")) return; // heartbeat
    const colon = line.indexOf(":");
    const field = colon < 0 ? line : line.slice(0, colon);
    let value = colon < 0 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "data") this.data.push(value);
  }
}

/** No bytes for this long (the server sends a heartbeat every 20 s): the stream is dead, reconnect. */
const STALL_MS = 45_000;
const MAX_BACKOFF_MS = 15_000;

const resyncListeners = new Set<() => void>();

/** Called when events may have been missed (the server said so, or the stream came back): refetch state. */
export function onServerResync(cb: () => void): () => void {
  resyncListeners.add(cb);
  return () => resyncListeners.delete(cb);
}

function resync() {
  for (const cb of [...resyncListeners]) cb();
}

/** Handles one SSE message: an event for `deliver`, or a resync request. */
export function handleMessage(data: string, deliver: (event: unknown) => void) {
  let v: unknown;
  try {
    v = JSON.parse(data);
  } catch {
    return;
  }
  if (v && typeof v === "object" && (v as { type?: unknown }).type === "resync") resync();
  else if (v && typeof v === "object") deliver(v);
}

/**
 * Follows the server's event stream until the returned function is called: reconnects with
 * backoff after a drop (and asks for a resync then), stops for good once the token is refused.
 */
export function serverEvents(deliver: (event: unknown) => void): () => void {
  const c = config;
  if (!c) throw new Error(NOT_AVAILABLE);
  let stopped = false;
  let current: AbortController | null = null;
  let retry: ReturnType<typeof setTimeout> | null = null;

  const run = async () => {
    let connectedBefore = false;
    let failures = 0;
    while (!stopped) {
      const controller = new AbortController();
      current = controller;
      let watchdog: ReturnType<typeof setTimeout> | null = null;
      const pet = () => {
        if (watchdog) clearTimeout(watchdog);
        watchdog = setTimeout(() => controller.abort(), STALL_MS);
      };
      try {
        pet();
        const res = await fetch("/api/events?ui=desktop", {
          headers: { Accept: "text/event-stream", Authorization: `Bearer ${c.token}` },
          cache: "no-store",
          credentials: "omit",
          signal: controller.signal,
        });
        if (res.status === 401) {
          stopped = true;
          unpaired(c.token);
          return;
        }
        if (!res.ok || !res.body) throw new Error(`events: ${res.status}`);
        failures = 0;
        // Back after a drop: whatever happened meanwhile was missed.
        if (connectedBefore) resync();
        connectedBefore = true;
        const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
        const parser = new SseParser((data) => handleMessage(data, deliver));
        try {
          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            pet();
            parser.push(value);
          }
        } finally {
          reader.releaseLock();
        }
      } catch {
        // dropped, stalled or refused: retry below
      } finally {
        if (watchdog) clearTimeout(watchdog);
      }
      if (stopped) return;
      failures++;
      const wait = Math.min(MAX_BACKOFF_MS, 500 * 2 ** Math.min(failures, 5));
      await new Promise<void>((resolve) => {
        retry = setTimeout(resolve, wait);
      });
    }
  };
  void run();
  return () => {
    stopped = true;
    if (retry) clearTimeout(retry);
    current?.abort();
  };
}
