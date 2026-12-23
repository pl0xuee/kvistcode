// Pure state for the voice assistant panel. The Rust session (src-tauri/src/voice_assistant)
// emits `va-event`s; `reduceVa` folds them into what the panel shows.

/** "paused" is one state for mute, pause listening and go to sleep: no connection and no
 * microphone until the user unmutes (button or shortcut). */
export type VaPhase = "off" | "connecting" | "listening" | "thinking" | "speaking" | "paused" | "error";

export interface VaCaption {
  role: "user" | "assistant";
  itemId: string;
  text: string;
  done: boolean;
}

export interface VaAction {
  id: string;
  kind: string;
  summary: string;
  agentId: string | null;
  ok: boolean;
  /** The whole text that was sent or the task that was given. */
  detail?: string;
  /** It can still be taken back. */
  canUndo?: boolean;
  /** It was taken back. */
  undone?: boolean;
}

/** One entry of the conversation as the backend remembers it (`va_log`). */
export interface VaLogEntry {
  /** The caption's `itemId`, the action's `id`, or the session's own. */
  id: string;
  /** Unix milliseconds. */
  at: number;
  /** "session": one began. */
  kind: "user" | "assistant" | "action" | "session";
  text: string;
  action?: VaAction;
}

/** One row of the panel's conversation, in the order things happened. */
export type VaRow =
  | ({ type: "caption" } & VaCaption)
  | ({ type: "action" } & VaAction)
  /** A session began here. */
  | { type: "session"; at: number };

/** A side effect the assistant wants to do; it runs only after the user confirms. */
export interface VaConfirm {
  id: string;
  kind: string;
  summary: string;
}

export type VaEvent =
  | { type: "state"; state: Exclude<VaPhase, "off">; message: string | null }
  | { type: "level"; input: number; output: number }
  | ({ type: "caption" } & VaCaption)
  | ({ type: "action" } & VaAction)
  | { type: "usage"; elapsedSecs: number; costUsd: number }
  | { type: "model"; model: string }
  | { type: "navigate"; view: string; agentId: string | null; section?: string | null }
  | ({ type: "confirm_action" } & VaConfirm)
  | { type: "confirm_done"; id: string; status: "confirmed" | "cancelled" | "expired" }
  | { type: "notice"; message: string | null }
  | { type: "working"; label: string | null }
  | { type: "ending_soon"; secs: number | null }
  | { type: "ended"; reason: string; error: boolean };

export interface VaState {
  phase: VaPhase;
  message: string | null;
  inputLevel: number;
  outputLevel: number;
  /** The conversation: what was said and done, this session's below an earlier one's. */
  log: VaRow[];
  /** What it is doing right now ("Checking your agents"). */
  working: string | null;
  /** The session time (`elapsedSecs`) at which it reaches its maximum length, once that is near. */
  endsAtSecs: number | null;
  elapsedSecs: number;
  costUsd: number;
  /** The model the session runs on, once it is connected. */
  model: string | null;
  /** A non-fatal message beside a live session (a transient API error, "Reconnected"). */
  notice: string | null;
  /** Actions waiting for the user's Confirm / Cancel. */
  confirms: VaConfirm[];
  /** Why the last session ended (shown until the panel is dismissed). */
  endedReason: string | null;
}

export const MAX_LOG = 400;

export const initialVa: VaState = {
  phase: "off",
  message: null,
  inputLevel: 0,
  outputLevel: 0,
  log: [],
  working: null,
  endsAtSecs: null,
  elapsedSecs: 0,
  costUsd: 0,
  model: null,
  notice: null,
  confirms: [],
  endedReason: null,
};

/** A fresh session. `earlier`: the conversation to keep above it. */
export function beginVa(earlier: VaRow[] = [], now = Date.now()): VaState {
  const log: VaRow[] = earlier.length ? [...earlier, { type: "session", at: now }] : [];
  return { ...initialVa, phase: "connecting", log };
}

/** Where the last session of `log` starts. */
function sessionStart(log: VaRow[]): number {
  return log.findLastIndex((r) => r.type === "session") + 1;
}

/** What was said and done in the last session of `log`. */
export function lastSession(log: VaRow[]): VaRow[] {
  return log.slice(sessionStart(log));
}

/** The last `count` sessions the backend remembers in which something was said or done, as rows.
 * `running`: the last one is still going on, so it counts even if nothing was said in it yet. */
export function logRows(entries: VaLogEntry[], count: number, running = false): VaRow[] {
  const sessions: { at: number; rows: VaRow[] }[] = [];
  entries.forEach((e) => {
    if (e.kind === "session" || !sessions.length) sessions.push({ at: e.at, rows: [] });
    const rows = sessions.at(-1)!.rows;
    if (e.kind === "action") {
      if (e.action) rows.push({ type: "action", ...e.action });
    } else if (e.kind !== "session" && e.text)
      rows.push({ type: "caption", role: e.kind, itemId: e.id, text: e.text, done: true });
  });
  return sessions
    .filter((s, i) => s.rows.length || (running && i === sessions.length - 1))
    .slice(-count)
    .flatMap((s, i): VaRow[] => (i ? [{ type: "session", at: s.at }, ...s.rows] : s.rows))
    .slice(-MAX_LOG);
}

/** The backend's conversation (`rows`), with what this window heard while asking for it. */
export function mergeLog(rows: VaRow[], heardSince: VaRow[]): VaRow[] {
  const log = [...rows];
  // A session that began meanwhile: its line is needed only if the backend didn't know it yet.
  let began: VaRow | null = null;
  for (const r of heardSince) {
    if (r.type === "session") {
      began = r;
      continue;
    }
    const i = log.findIndex((x) => sameRow(x, r));
    if (i >= 0) log[i] = r;
    else {
      if (began && log.length && log.at(-1)!.type !== "session") log.push(began);
      log.push(r);
    }
    began = null;
  }
  return log.slice(-MAX_LOG);
}

/** Two versions of one caption (its text grows while it is spoken) or of one action. */
function sameRow(a: VaRow, b: VaRow): boolean {
  if (a.type === "action") return b.type === "action" && a.id === b.id;
  return a.type === "caption" && b.type === "caption" && a.itemId === b.itemId && a.role === b.role;
}

/** Replaces the row `same` finds in the last session, or adds `row` at the end. */
function putRow(log: VaRow[], row: VaRow, same: (r: VaRow) => boolean, from = sessionStart(log)): VaRow[] {
  const i = log.findIndex((r, j) => j >= from && same(r));
  return i >= 0 ? log.map((r, j) => (j === i ? row : r)) : [...log, row].slice(-MAX_LOG);
}

/** An action as it is now: the same one (by id) changes in place. */
export function putAction(log: VaRow[], action: VaAction): VaRow[] {
  return putRow(log, { type: "action", ...action }, (r) => r.type === "action" && r.id === action.id, 0);
}

export function reduceVa(s: VaState, e: VaEvent): VaState {
  switch (e.type) {
    case "state":
      if (!isLive(s)) {
        // An error that arrives after the session ended must not resurrect the panel.
        if (e.state === "error") return s.endedReason !== null ? s : { ...s, phase: e.state, message: e.message };
        // Another session, maybe another window's: below what was said in this one.
        s = beginVa(lastSession(s.log));
      }
      return e.state === "paused"
        ? {
            ...s,
            phase: e.state,
            message: e.message,
            inputLevel: 0,
            outputLevel: 0,
            notice: null,
            working: null,
          }
        : { ...s, phase: e.state, message: e.message };
    case "level":
      // Nothing is heard while paused, whatever a late event says.
      return s.phase === "paused" ? s : { ...s, inputLevel: e.input, outputLevel: e.output };
    case "caption": {
      const { type: _t, ...cap } = e;
      void _t;
      const same = (r: VaRow) => r.type === "caption" && r.itemId === cap.itemId && r.role === cap.role;
      return { ...s, log: putRow(s.log, { type: "caption", ...cap }, same) };
    }
    case "action": {
      const { type: _t, ...action } = e;
      void _t;
      return { ...s, log: putAction(s.log, action) };
    }
    case "usage":
      return { ...s, elapsedSecs: e.elapsedSecs, costUsd: e.costUsd };
    case "model":
      return { ...s, model: e.model };
    case "navigate":
      return s;
    case "confirm_action": {
      if (!isLive(s)) return s;
      const { type: _t, ...c } = e;
      void _t;
      return s.confirms.some((x) => x.id === c.id) ? s : { ...s, confirms: [...s.confirms, c] };
    }
    case "confirm_done":
      return { ...s, confirms: s.confirms.filter((c) => c.id !== e.id) };
    case "notice":
      return isLive(s) ? { ...s, notice: e.message } : s;
    case "working":
      return isLive(s) ? { ...s, working: e.label } : s;
    case "ending_soon":
      return isLive(s) ? { ...s, endsAtSecs: e.secs === null ? null : s.elapsedSecs + e.secs } : s;
    case "ended":
      return {
        ...s,
        notice: null,
        working: null,
        endsAtSecs: null,
        confirms: [],
        phase: e.error ? "error" : "off",
        message: e.error ? e.reason : null,
        endedReason: e.reason,
        inputLevel: 0,
        outputLevel: 0,
      };
  }
}

/** True while a session exists (connecting through speaking). A transient error is a
 * `notice` on a live phase, never the "error" phase, which only follows a real end. */
export function isLive(s: Pick<VaState, "phase">): boolean {
  return s.phase !== "off" && s.phase !== "error";
}

/** "Ending in 1 min", then in seconds; null while the end isn't near, or while paused (that time isn't counted). */
export function endingLabel(s: Pick<VaState, "endsAtSecs" | "elapsedSecs" | "phase">): string | null {
  if (s.endsAtSecs === null || s.phase === "paused") return null;
  const left = Math.max(0, s.endsAtSecs - s.elapsedSecs);
  if (left >= 45) return `Ending in ${Math.round(left / 60)} min`;
  return left > 5 ? `Ending in ${left} sec` : "Ending now";
}

/** Why a session ended, as a sentence for the panel. */
export function endedText(reason: string | null): string {
  if (!reason || reason === "ended") return "Session ended";
  if (reason === "the connection to the browser was lost") return "The connection to this browser was lost";
  return reason[0]!.toUpperCase() + reason.slice(1);
}

export function formatElapsed(secs: number): string {
  const m = Math.floor(secs / 60);
  const r = Math.max(0, Math.floor(secs % 60));
  return `${m}:${r.toString().padStart(2, "0")}`;
}

/** Cost estimates are small; keep cents visible. */
export function formatCost(usd: number): string {
  if (usd < 0.005) return "<$0.01";
  return `$${usd.toFixed(2)}`;
}

/** "gpt-realtime-2.1-mini" as people write it: "GPT-Realtime 2.1 mini". Other ids as they are. */
export function modelName(id: string): string {
  const m = /^gpt-(live|realtime)(?:-(.+))?$/.exec(id);
  if (!m) return id;
  const family = m[1] === "live" ? "GPT-Live" : "GPT-Realtime";
  return m[2] ? `${family} ${m[2].replace(/-(?=[a-z])/g, " ")}` : family;
}

export const PHASE_LABEL: Record<Exclude<VaPhase, "off">, string> = {
  connecting: "Connecting…",
  listening: "Listening",
  thinking: "Thinking…",
  speaking: "Speaking",
  paused: "Paused",
  error: "Something went wrong",
};

export const VA_MODEL_DEFAULT = "gpt-realtime-2.1-mini";
export const VA_MODEL_BEST = "gpt-realtime-2.1";
export const VA_MODEL_LIVE = "gpt-live-1.2";
/** The models offered in Settings; any other id can be typed under Advanced. */
export const VA_MODEL_CHOICES = [
  {
    value: VA_MODEL_DEFAULT,
    label: "Cheaper (default)",
    description: "About a third of the cost. Handles everyday requests well.",
  },
  {
    value: VA_MODEL_BEST,
    label: "Best quality",
    description:
      "OpenAI's strongest voice model. Better with names and numbers, noisy rooms and multi-step requests. About 3× the cost.",
  },
  {
    value: VA_MODEL_LIVE,
    label: "GPT-Live",
    description:
      "Keeps listening while it talks, for a more natural conversation. About $0.05 for every minute a session is open, plus a little for the work it does.",
  },
] as const;
export const VA_DEFAULT_VOICES = [
  "marin",
  "cedar",
  "alloy",
  "ash",
  "ballad",
  "coral",
  "echo",
  "sage",
  "shimmer",
  "verse",
];
export const VA_SHORTCUT = ["Shift", "A"] as const;
