// Commands and live events over HTTP, for the desktop UI served by kvistcode-server:
//   POST /api/invoke/<command>   the same arguments Tauri's invoke takes, JSON in and out
//   GET  /api/events?ui=desktop  server-sent events, one core event per message
// Bearer token in a header (never a cookie, never the URL).

import { clearPairing, type DeviceLevel } from "./auth";
import { needsKey, sendOnce, withKey } from "./idempotency";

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

/** A command the browser answers itself; rejects with a message string, like `serverInvoke`. */
export type BrowserCommand = (args: Record<string, unknown>) => unknown;

const browserCommands = new Map<string, BrowserCommand>();

/**
 * Answers `command` in the browser instead of sending it to the server (a notification, a sound,
 * a download: "adapted" with level `-` in scripts/web_commands/). Register from a file in
 * ./browser/, which loads every file there by itself. It counts as available (`canInvoke`).
 */
export function browserCommand(name: string, run: BrowserCommand): void {
  browserCommands.set(name, run);
}

/** Whether this browser may call `command` here (done in the browser, or served at a level it has). */
export function canInvoke(command: string): boolean {
  if (browserCommands.has(command)) return true;
  const need = config?.commands[command];
  return need !== undefined && (need === "phone" || config?.level === "full");
}

/** Why `command` can't be called here: not served, or served for browsers paired with full access only. */
export function whyNot(command: string): string | null {
  if (canInvoke(command)) return null;
  return config?.commands[command] ? NEEDS_FULL : NOT_AVAILABLE;
}

let repairing = 0;

/**
 * Runs `run` (which pairs this browser again, after "Unpair all") without a refused token sending
 * the page to the pairing screen meanwhile. The caller reloads when it is done.
 */
export async function whileRepairing<T>(run: () => Promise<T>): Promise<T> {
  repairing++;
  try {
    return await run();
  } finally {
    repairing--;
  }
}

/** The paired token stopped working: forget it and start over at the pairing screen. */
function unpaired(token: string) {
  if (repairing > 0) return;
  clearPairing(token);
  if (typeof location !== "undefined") location.reload();
}

/** Like Tauri's invoke: resolves with the command's result, rejects with a plain message string. */
export async function serverInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const local = browserCommands.get(command);
  if (local) {
    try {
      return (await local(args ?? {})) as T;
    } catch (e) {
      throw typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
    }
  }
  const c = config;
  if (!c || !(command in c.commands)) throw NOT_AVAILABLE;
  if (!canInvoke(command)) throw NEEDS_FULL;
  let res: Response;
  // A new agent or a prompt carries a key, so a retry after a dropped connection runs it once.
  const body = JSON.stringify(withKey(command, args ?? {}));
  const post = () =>
    fetch(`/api/invoke/${encodeURIComponent(command)}`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${c.token}`,
        Accept: "application/json",
        "Content-Type": "application/json",
      },
      body,
      cache: "no-store",
      credentials: "omit",
    });
  try {
    res = await (needsKey(command) ? sendOnce(post) : post());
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

const windowListeners = new Map<string, Set<(payload: unknown) => void>>();

/**
 * The desktop window's own events (what api.ts `listen`s to in Tauri, like "va-event"), for when
 * the server sends one as `{"type": "window_event", "event": <name>, "payload": ...}` on the stream.
 */
export function onWindowEvent(event: string, cb: (payload: unknown) => void): () => void {
  let set = windowListeners.get(event);
  if (!set) windowListeners.set(event, (set = new Set()));
  set.add(cb);
  return () => {
    set.delete(cb);
  };
}

/** Handles one SSE message: an event for `deliver`, a window event, or a resync request. */
export function handleMessage(data: string, deliver: (event: unknown) => void) {
  let v: unknown;
  try {
    v = JSON.parse(data);
  } catch {
    return;
  }
  if (!v || typeof v !== "object") return;
  const m = v as { type?: unknown; event?: unknown; payload?: unknown };
  if (m.type === "resync") resync();
  else if (m.type === "channel") deliverChannel(v as { id?: unknown; message?: unknown });
  else if (m.type === "window_event") {
    if (typeof m.event === "string") for (const cb of [...(windowListeners.get(m.event) ?? [])]) cb(m.payload);
  } else deliver(v);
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

const channels = new Map<string, (message: unknown) => void>();

/** How long a channel keeps listening after its command returned (its last messages may still be on the way). */
const CHANNEL_LINGER_MS = 1500;

function deliverChannel(m: { id?: unknown; message?: unknown }) {
  if (typeof m.id === "string") channels.get(m.id)?.(m.message);
}

function newChannelId(): string {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  return `ch-${Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

/**
 * A command that streams to a Tauri `Channel` (like `pull_local_model`'s `onProgress`): the
 * argument `key` gets a fresh channel id instead, and the server sends each message as
 * `{"type": "channel", "id": <id>, "message": ...}` on the event stream, for `onMessage`.
 * Resolves and rejects like `serverInvoke`.
 */
export async function serverInvokeWithChannel<T, M>(
  command: string,
  args: Record<string, unknown>,
  key: string,
  onMessage: (message: M) => void,
): Promise<T> {
  const id = newChannelId();
  channels.set(id, (message) => onMessage(message as M));
  try {
    return await serverInvoke<T>(command, { ...args, [key]: id });
  } finally {
    setTimeout(() => channels.delete(id), CHANNEL_LINGER_MS);
  }
}
