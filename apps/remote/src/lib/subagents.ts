/**
 * Which sub-agents are still running. The phone's copy of the desktop's `subagentRuns`
 * (`lib/agents.ts`): a background sub-agent's call completes at launch yet it keeps running
 * (its results arrive as new turns), so "running" is judged from the agent's state and the clock.
 * Sub-agent management calls (`subagent.control`: Codex wait/close/send) are never counted.
 */
import { useEffect, useMemo, useState } from "react";
import { choiceName } from "./config";
import { isBusy } from "./meta";
import { isLauncher, startsTurn } from "./rows";
import { useStore } from "./store";
import type { Agent, ConfigOption, SubagentInfo, TimelineItem, ToolCallItem } from "./types";
import { toolTitle } from "./toolTitle";

export interface SubagentRun {
  itemId: string;
  toolCallId: string;
  state: "running" | "done" | "failed";
  background: boolean;
  /** A workflow run: it has its own card and count, and is not a sub-agent to wait on. */
  workflow: boolean;
}

export interface SubagentClock {
  now: number;
  /** The agent can still be waiting on them: not stopped, errored or interrupted. */
  live: boolean;
}

const unfinished = (s: ToolCallItem["status"]) => s === "in_progress" || s === "pending";

/** A background sub-agent counts as running while a child call is unfinished or active this recently. */
export const SUBAGENT_ACTIVE_WINDOW_MS = 90_000;
/** A just-launched background sub-agent counts as running this long, to produce its first child call. */
export const SUBAGENT_LAUNCH_GRACE_MS = 60_000;
/** An unfinished child call older than this is stale (idle agent), not a sign of life. */
const SUBAGENT_STALE_CHILD_MS = 30 * 60_000;
/** Resolution of the sub-agent clock. */
export const SUBAGENT_TICK_MS = 5_000;
/** How long "waiting on sub-agents" outlives the last counted running one (brief idle gaps between turns). */
export const WAITING_HOLD_MS = 6_000;

/** Whether an agent's status allows background sub-agents to still be running. */
export function isSubagentLive(status: Agent["status"]): boolean {
  return status !== "stopped" && status !== "error" && status !== "interrupted";
}

/**
 * Whether a launcher runs in the background: flagged by the request, or reported by the result
 * ("Async agent launched"), which is all a custom agent that always runs that way shows.
 */
const ASYNC_LAUNCH_RE =
  /^(?:async agent launched|sub-?agent launched|created the following subagent)|running in the background|launched in (?:the )?background|runs in the background|will send you a message when it/i;

export function isBackgroundLaunch(it: ToolCallItem): boolean {
  const sa = it.subagent;
  if (!sa || sa.control || sa.workflow) return !!sa?.background;
  if (sa.background) return true;
  const out = (it.output ?? "").trim();
  // Launch stubs are short; a long finished report that mentions "in the background" is not one.
  if (out.length > 1024) return false;
  return ASYNC_LAUNCH_RE.test(out) || /"conversationId"\s*:/.test(out);
}

/**
 * A fork (Claude's copy of the main agent) ends with a plain message, never a SubagentHandback, so
 * nothing in the timeline says it is done: only its own calls tell that it still works.
 */
const isFork = (it: ToolCallItem) => it.subagent?.kind?.trim().toLowerCase() === "fork";

export function hasBackgroundSubagent(items: TimelineItem[] | undefined): boolean {
  return !!items && items.some((it) => isLauncher(it) && isBackgroundLaunch(it));
}

/** Matches a Claude Code background helper launch whose transcript `GET /api/background` judges directly. */
export function isHelperTaskLaunch(it: ToolCallItem): boolean {
  if (!isLauncher(it) || it.subagent?.workflow) return false;
  const out = (it.output ?? "").trimStart();
  return /^async agent launched successfully\b/i.test(out) && /\bagentId:\s*[\w-]+/.test(out) && /output_file:\s*\S+\.output\b/.test(out);
}

/**
 * Sub-agents known to be finished whatever the clock says: those that called SubagentHandback
 * (by launcher toolCallId, unless resumed by a later SendMessage), and background ones the agent
 * stopped with TaskStop / manage_subagents.
 */
function finishedSignals(items: readonly TimelineItem[]): {
  handedBack: Map<string, number>;
  lastChildIdx: Map<string, number>;
  resumed: Map<string, [number, number]>;
  stopped: Set<string>;
  killedAllBefore: number;
} {
  const handedBack = new Map<string, number>();
  const lastChildIdx = new Map<string, number>();
  const resumed = new Map<string, [number, number]>();
  const stopped = new Set<string>();
  let killedAllBefore = -1;
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    if (it.kind !== "tool_call") continue;
    if (it.parentToolCallId) {
      if (/^SubagentHandback\b/i.test(it.title)) handedBack.set(it.parentToolCallId, i);
      lastChildIdx.set(it.parentToolCallId, i);
    }
    if (it.status === "completed") {
      const out = it.output ?? "";
      if (/^TaskStop\b/.test(it.title)) {
        const id = /"task_id"\s*:\s*"([\w-]+)"/.exec(out)?.[1] ?? /stopped task:\s*([\w-]+)/i.exec(out)?.[1];
        if (id) stopped.add(id);
      } else if (/^manage_subagents\b/i.test(it.title)) {
        if (/\bkill_all\b|killed all/i.test(out)) killedAllBefore = i;
        for (const m of out.matchAll(/"?conversationId"?\s*[:=]\s*"?([\w-]+)"?/gi)) stopped.add(m[1]);
      } else if (/^SendMessage\b/.test(it.title)) {
        const id = /"resumedAgentId"\s*:\s*"([\w-]+)"/.exec(out)?.[1];
        if (id) resumed.set(id, [i, it.ts]);
      }
    }
  }
  return { handedBack, lastChildIdx, resumed, stopped, killedAllBefore };
}

/** The id a background launch reported ("agentId: …" or Antigravity "conversationId"), which stop/kill tools name. */
const launchId = (it: ToolCallItem) =>
  /\bagentId:\s*([\w-]+)/.exec(it.output ?? "")?.[1] ?? /"conversationId"\s*:\s*"([\w-]+)"/.exec(it.output ?? "")?.[1];

/** A step title on one line: a multi-line command shows only its first line. */
export function stepLabel(title: string): string {
  const first = title.split("\n").find((l) => l.trim()) ?? "";
  return first.replace(/\s+/g, " ").trim();
}

/**
 * When the last time-based rule of `subagentRuns` stops applying to any background sub-agent: past
 * this instant a clock tick can no longer change the result (0: no background sub-agent to watch).
 * It is the latest of each launch grace, each last child activity window, and the stale limit of a
 * still-open child call.
 */
export function clockExpiry(items: TimelineItem[] | undefined): number {
  if (!items || !hasBackgroundSubagent(items)) return 0;
  const lastChildTs = new Map<string, number>();
  const openChildTs = new Map<string, number>();
  for (const it of items) {
    if (it.kind === "tool_call" && it.parentToolCallId) {
      lastChildTs.set(it.parentToolCallId, Math.max(it.ts, lastChildTs.get(it.parentToolCallId) ?? 0));
      if (unfinished(it.status)) openChildTs.set(it.parentToolCallId, Math.max(it.ts, openChildTs.get(it.parentToolCallId) ?? 0));
    }
  }
  let expiry = 0;
  for (const it of items) {
    if (!isLauncher(it) || !isBackgroundLaunch(it) || it.status !== "completed") continue;
    const last = lastChildTs.get(it.toolCallId);
    const open = openChildTs.get(it.toolCallId);
    expiry = Math.max(
      expiry,
      it.ts + SUBAGENT_LAUNCH_GRACE_MS,
      last === undefined ? 0 : last + SUBAGENT_ACTIVE_WINDOW_MS,
      open === undefined ? 0 : open + SUBAGENT_STALE_CHILD_MS,
    );
  }
  return expiry;
}

/**
 * Sub-agents that are running, plus those that finished during the current turn. `busy`: the
 * agent is working; a sub-agent whose call is still open only counts while it is (an idle agent's
 * leftover open call is stale). A background sub-agent counts as running when the agent is live
 * and ANY of: (a) busy and the call is after the last user message; (b) a child call is
 * unfinished or the latest child activity is within SUBAGENT_ACTIVE_WINDOW_MS; (c) it launched
 * within SUBAGENT_LAUNCH_GRACE_MS. Without a `clock` only (a) applies.
 * With a clock, (a) does not apply to a fork (see `isFork`).
 */
export function subagentRuns(items: TimelineItem[] | undefined, busy: boolean, clock?: SubagentClock): SubagentRun[] {
  if (!items) return [];
  let turnStartIdx = 0;
  for (let i = items.length - 1; i >= 0; i--) {
    if (startsTurn(items[i])) {
      turnStartIdx = i;
      break;
    }
  }
  const lastChildTs = new Map<string, number>();
  const openChildTs = new Map<string, number>();
  for (const it of items) {
    if (it.kind === "tool_call" && it.parentToolCallId) {
      lastChildTs.set(it.parentToolCallId, Math.max(it.ts, lastChildTs.get(it.parentToolCallId) ?? 0));
      if (unfinished(it.status)) openChildTs.set(it.parentToolCallId, Math.max(it.ts, openChildTs.get(it.parentToolCallId) ?? 0));
    }
  }
  const { handedBack, lastChildIdx, resumed, stopped, killedAllBefore } = finishedSignals(items);
  const runs: SubagentRun[] = [];
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    if (!isLauncher(it)) continue;
    const bg = isBackgroundLaunch(it);
    const open = unfinished(it.status) || (bg && it.status === "completed" && i > turnStartIdx);
    let running = open && busy;
    const id = bg ? launchId(it) : undefined;
    const resume = id !== undefined ? resumed.get(id) : undefined;
    const handback = handedBack.get(it.toolCallId);
    const reported =
      handback !== undefined && lastChildIdx.get(it.toolCallId) === handback && !(resume && resume[0] > handback);
    if (bg && clock && it.status === "completed") {
      const lastTs = Math.max(lastChildTs.get(it.toolCallId) ?? 0, resume?.[1] ?? 0) || undefined;
      const openTs = openChildTs.get(it.toolCallId);
      running =
        clock.live &&
        ((running && !isFork(it)) ||
          (openTs !== undefined && (busy || clock.now - openTs < SUBAGENT_STALE_CHILD_MS)) ||
          (lastTs !== undefined && clock.now - lastTs < SUBAGENT_ACTIVE_WINDOW_MS) ||
          clock.now - it.ts < SUBAGENT_LAUNCH_GRACE_MS ||
          // Sub-agents here report when done, so one that hasn't is only quiet.
          (handedBack.size > 0 && !isFork(it) && clock.now - Math.max(lastTs ?? 0, it.ts) < SUBAGENT_STALE_CHILD_MS));
    }
    if (reported || (id !== undefined && stopped.has(id)) || (bg && i < killedAllBefore)) running = false;
    if (!running && i <= turnStartIdx) continue;
    if (!running && unfinished(it.status)) continue; // stale: open call of an idle agent
    runs.push({ itemId: it.id, toolCallId: it.toolCallId, state: running ? "running" : it.status === "failed" ? "failed" : "done", background: bg, workflow: !!it.subagent?.workflow });
  }
  return runs;
}

export const runningCount = (runs: readonly SubagentRun[]) => runs.reduce((n, r) => n + (r.state === "running" && !r.workflow ? 1 : 0), 0);

const bucket = (offset = 0) => Math.floor((Date.now() + offset) / SUBAGENT_TICK_MS) * SUBAGENT_TICK_MS;

/**
 * A clock that ticks every SUBAGENT_TICK_MS while `live` and a time-based rule can still change
 * something (`expiry`, from clockExpiry): an idle agent with an old background launcher in its
 * history doesn't wake the timeline up forever. Adjusted by `serverClockOffset` so phone-vs-computer
 * clock skew never causes sub-agent status to flicker.
 */
export function useSubagentNow(live: boolean, expiry: number): number {
  const offset = useStore((s) => s.serverClockOffset);
  const [now, setNow] = useState(() => bucket(offset));
  const enabled = live && expiry > now;
  useEffect(() => {
    setNow(bucket(offset));
    if (!enabled) return;
    const id = setInterval(() => setNow(bucket(offset)), SUBAGENT_TICK_MS);
    return () => clearInterval(id);
  }, [enabled, offset]);
  return now;
}

const NO_IDS: ReadonlySet<string> = new Set();

export interface SubagentState {
  /** Running sub-agents (not counting control calls). */
  running: number;
  /** The sub-agents of this turn, running or finished (see `runningSubagents`). */
  runs: SubagentRun[];
  /** toolCallIds of background sub-agents counted as running (their launch call already completed). */
  bgRunning: ReadonlySet<string>;
}

/** Sub-agent state for the open conversation; `bgRunning` keeps its identity while its contents don't change. */
export function useSubagentState(agent: Pick<Agent, "status">, items: TimelineItem[]): SubagentState {
  const busy = isBusy(agent.status);
  const live = isSubagentLive(agent.status);
  const expiry = useMemo(() => clockExpiry(items), [items]);
  const now = useSubagentNow(live, expiry);
  const runs = useMemo(() => subagentRuns(items, busy, { now, live }), [items, busy, now, live]);
  const key = runs.filter((r) => r.state === "running" && r.background).map((r) => r.toolCallId).join(",");
  const bgRunning = useMemo(() => (key ? new Set(key.split(",")) : NO_IDS), [key]);
  return { running: runningCount(runs), runs, bgRunning };
}

/** A running sub-agent, as the live status line lists it. */
export interface RunningSubagent {
  id: string;
  kind: string;
  description: string;
  /** What the launch asked for; absent fields inherit the main agent's. */
  model: string | null;
  effort: string | null;
  /** When it was launched (ms). */
  startedAt: number;
  /** Tool calls it has made so far, counting those of sub-agents it started itself. */
  toolCalls: number;
  /** Title of its newest call (descending into sub-agents it started), if it made any. */
  step?: string | null;
}

/** The running sub-agents among `runs`, in launch order. */
export function runningSubagents(items: readonly TimelineItem[], runs: readonly SubagentRun[]): RunningSubagent[] {
  const running = new Set(runs.filter((r) => r.state === "running" && !r.workflow).map((r) => r.itemId));
  if (!running.size) return [];
  const byParent = new Map<string, ToolCallItem[]>();
  for (const it of items) {
    if (it.kind === "tool_call" && it.parentToolCallId) {
      const l = byParent.get(it.parentToolCallId);
      if (l) l.push(it);
      else byParent.set(it.parentToolCallId, [it]);
    }
  }
  const count = (toolCallId: string, seen: Set<string>): number => {
    if (seen.has(toolCallId)) return 0;
    seen.add(toolCallId);
    let n = 0;
    for (const c of byParent.get(toolCallId) ?? []) n += 1 + (c.subagent && !c.subagent.control ? count(c.toolCallId, seen) : 0);
    return n;
  };
  const newest = (toolCallId: string, seen: Set<string>): string | null => {
    if (seen.has(toolCallId)) return null;
    seen.add(toolCallId);
    const kids = byParent.get(toolCallId);
    const last = kids?.[kids.length - 1];
    if (!last) return null;
    return (last.subagent && !last.subagent.control ? newest(last.toolCallId, seen) : null) ?? stepLabel(toolTitle(last));
  };
  const out: RunningSubagent[] = [];
  for (const it of items) {
    if (it.kind !== "tool_call" || !running.has(it.id)) continue;
    const s = it.subagent;
    const step = newest(it.toolCallId, new Set());
    out.push({
      id: it.id,
      kind: s?.kind?.trim() || "Sub-agent",
      description: s?.description?.trim() || it.title,
      model: s?.model?.trim() || null,
      effort: s?.effort?.trim() || null,
      startedAt: it.ts,
      toolCalls: count(it.toolCallId, new Set()),
      ...(step ? { step } : {}),
    });
  }
  return out;
}

/** The main agent's current model and effort: what a sub-agent that names none runs on. */
export interface InheritedConfig {
  model: string | null;
  effort: string | null;
  /**
   * Set for a Claude agent when the computer says which model helpers run on (null: none set). Claude Code
   * runs a general-purpose sub-agent the launch names no model for on it, while a sub-agent defined
   * elsewhere may choose its own, so then the chips only say what is known.
   */
  claude?: { helper: string | null; helperEffort?: string };
}

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/**
 * `helperModel`: the computer's helper model (null: none; undefined: an older server didn't say).
 * `helperEffort`: the effort helpers run at (null: Claude decides).
 */
export function inheritedConfig(
  agent: Pick<Agent, "configOptions" | "model"> & { provider?: string },
  helperModel?: string | null,
  helperEffort?: string | null,
): InheritedConfig {
  const opts = agent.configOptions ?? [];
  const pick = (o: ConfigOption | undefined) => (o?.currentValue ? choiceName(o) : null);
  const modelOpt = opts.find((o) => o.category === "model" || o.id === "model");
  const effortOpt = opts.find(
    (o) => o !== modelOpt && (o.category === "thought_level" || /effort|reasoning|thinking/i.test(o.id)),
  );
  const model = pick(modelOpt);
  const base = { model: model ?? agent.model ?? null, effort: pick(effortOpt) };
  if (agent.provider !== "claude" || helperModel === undefined) return base;
  const helper = helperModel ? capitalize(helperModel) : null;
  return { ...base, claude: helperEffort ? { helper, helperEffort: capitalize(helperEffort) } : { helper } };
}

/**
 * The agent's own helper choice (from the computer's composer) over the computer's settings: `same` / `auto` mean
 * none, an unset one follows the setting. `undefined` (an older server) stays as is.
 */
export function agentHelperChoice(
  agent: { subagentModel?: string | null; subagentEffort?: string | null },
  helperModel: string | null | undefined,
  helperEffort: string | null | undefined,
): { helperModel: string | null | undefined; helperEffort: string | null | undefined } {
  if (helperModel === undefined) return { helperModel, helperEffort };
  const pick = (own: string | null | undefined, setting: string | null | undefined, none: string) =>
    !own ? (setting ?? null) : own === none ? null : own;
  return {
    helperModel: pick(agent.subagentModel, helperModel, "same"),
    helperEffort: pick(agent.subagentEffort, helperEffort, "auto"),
  };
}

type HelperAgent = Pick<Agent, "configOptions" | "model"> & {
  provider?: string;
  subagentModel?: string | null;
  subagentEffort?: string | null;
};

/** `inheritedConfig` with the helper model the computer sent (or the agent's own choice). */
export function useInheritedConfig(agent: HelperAgent): InheritedConfig {
  const settingModel = useStore((s) => s.helperModel);
  const settingEffort = useStore((s) => s.helperEffort);
  return useMemo(() => {
    const h = agentHelperChoice(agent, settingModel, settingEffort);
    return inheritedConfig(agent, h.helperModel, h.helperEffort);
  }, [
    agent.configOptions,
    agent.model,
    agent.provider,
    agent.subagentModel,
    agent.subagentEffort,
    settingModel,
    settingEffort,
  ]);
}

/** Sub-agent kinds Claude Code runs on the main agent's model when the launch names none. */
const RUNS_ON_PARENT = new Set(["plan", "fork"]);
/** No definition of its own (a running one without a kind is labelled "Sub-agent"). */
const GENERAL = new Set(["", "general-purpose", "sub-agent"]);

export interface SubagentChip {
  key: "model" | "effort";
  text: string;
  /** Not named by the launch: the main agent's value. */
  inherited: boolean;
}

/**
 * Model and effort chips for a sub-agent. A value the launch didn't name shows as "inherits" with the
 * main agent's when it runs on that, as the helper model for a Claude general-purpose one when one is
 * set (also when the launch names a model: the computer's hook replaces it), or not at all when that
 * isn't known (nothing is invented). Claude Code picks the launch's model,
 * else the sub-agent definition's, else the helper model, else the main agent's.
 */
export function subagentChips(info: Pick<SubagentInfo, "model" | "effort" | "kind"> | undefined, inherited?: InheritedConfig): SubagentChip[] {
  const out: SubagentChip[] = [];
  const model = info?.model?.trim();
  const kind = info?.kind?.trim().toLowerCase() ?? "";
  const helper = inherited?.claude?.helper ?? null;
  let onParent = true;
  if (!model && inherited?.claude) onParent = RUNS_ON_PARENT.has(kind) || (GENERAL.has(kind) && !helper);
  // The computer's hook holds a Claude helper that names a model to the helper setting.
  if (model && helper) out.push({ key: "model", text: `${helper}, helper setting`, inherited: true });
  else if (model) out.push({ key: "model", text: model, inherited: false });
  else if (onParent && inherited?.model) out.push({ key: "model", text: `inherits ${inherited.model}`, inherited: true });
  else if (helper && GENERAL.has(kind)) out.push({ key: "model", text: `${helper}, helper setting`, inherited: true });
  // The main agent's effort applies only while the sub-agent runs on the main agent's model.
  const effort = info?.effort?.trim();
  // The helper effort setting holds a named effort (the computer's hook) and sets it for general-purpose helpers.
  const helperEffort = inherited?.claude?.helperEffort;
  if (helperEffort && (effort || GENERAL.has(kind))) out.push({ key: "effort", text: `${helperEffort}, helper setting`, inherited: true });
  else if (effort) out.push({ key: "effort", text: `${effort} effort`, inherited: false });
  else if ((!inherited?.claude || (!model && onParent)) && inherited?.effort) out.push({ key: "effort", text: `inherits ${inherited.effort} effort`, inherited: true });
  return out;
}

/** `value`, but a drop back to `empty` only takes effect after it stayed that way for `ms`. */
export function useHeld<T>(value: T, empty: T, ms: number): T {
  const [held, setHeld] = useState(value);
  const isEmpty = value === empty;
  useEffect(() => {
    if (!isEmpty) {
      setHeld(value);
      return;
    }
    const t = setTimeout(() => setHeld(empty), ms);
    return () => clearTimeout(t);
  }, [value, empty, isEmpty, ms]);
  return isEmpty ? held : value;
}

/**
 * How many background sub-agents of an idle agent may still be running (workflow runs and
 * transcript-judged Claude helpers are counted by `GET /api/background`, not re-guessed here
 * once `backgroundSynced` is true). A number, so streamed text re-renders nothing.
 */
export function useBackgroundSubagentCount(agentId: string | null | undefined): number {
  const expiry = useStore((s) => (agentId ? clockExpiry(s.timelines[agentId]?.items) : 0));
  const live = useStore((s) => (agentId && s.agents[agentId]?.status === "idle" ? true : false));
  const synced = useStore((s) => s.backgroundSynced);
  const now = useSubagentNow(live, expiry);
  return useStore((s) => {
    const items = agentId ? s.timelines[agentId]?.items : undefined;
    if (!agentId || !live || !items) return 0;
    const judged = synced
      ? new Set(items.filter((it): it is ToolCallItem => it.kind === "tool_call" && isHelperTaskLaunch(it)).map((it) => it.toolCallId))
      : undefined;
    return subagentRuns(items, false, { now, live }).filter(
      (r) => r.state === "running" && r.background && !r.workflow && !judged?.has(r.toolCallId),
    ).length;
  });
}

/**
 * The running sub-agents for the dock chip. Subscribes to a string key of what the chip shows, so streamed
 * text (which changes the items every frame) re-renders nothing while the list stays the same.
 */
export function useRunningSubagentList(agentId: string): RunningSubagent[] {
  const expiry = useStore((s) => clockExpiry(s.timelines[agentId]?.items));
  const live = useStore((s) => (s.agents[agentId] ? isSubagentLive(s.agents[agentId].status) : false));
  const now = useSubagentNow(live, expiry);
  const key = useStore((s) => {
    const agent = s.agents[agentId];
    const items = s.timelines[agentId]?.items;
    if (!agent || !items) return "";
    const runs = subagentRuns(items, isBusy(agent.status), { now, live: isSubagentLive(agent.status) });
    if (!runs.some((r) => r.state === "running" && !r.workflow)) return "";
    return JSON.stringify(runningSubagents(items, runs));
  });
  return useMemo(() => (key ? (JSON.parse(key) as RunningSubagent[]) : []), [key]);
}
