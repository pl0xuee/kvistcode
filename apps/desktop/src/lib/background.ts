// "Background work still running" for an agent whose own turn has ended: Workflow runs it launched,
// commands, helpers and monitors Claude Code started in the background, and other background
// sub-agents. Pure helpers (what counts, how it reads); the live store and the tracker that feeds
// it are in store/background.ts.
//
// What is known and what is not:
//  * A Workflow run is known: its transcript folder says running / finished (`workflow_progress`).
//  * A Claude Code background command, helper or monitor is known: the files Claude Code writes
//    for it say when it ends (`background_tasks`, core `background.rs`).
//  * A background sub-agent is not: Claude gives no finish signal, so it counts only while the app
//    sees signs of life (see `subagentRuns`), and is always worded softly ("may be running").
import { pluralize } from "./format";
import type { BackgroundTasks, TimelineItem } from "./types";
import { workflowKey, type WorkflowCall, type WorkflowEntry } from "./workflows";

/** What the backend's "turn ended" alert starts with when work it launched is still running (core `workflow::TURN_ONLY_PREFIX`). */
export const TURN_ONLY_PREFIX = "Finished its turn.";

export interface BackgroundWork {
  /** Workflow runs known to be running. */
  workflows: number;
  /** Agents working / in total across those runs (0 until a report has been read). */
  wfWorking: number;
  wfTotal: number;
  /** Background sub-agents that may still be running (nothing tells when they end). */
  subagents: number;
  /** Claude Code background commands, helpers and monitors known to be running (`background_tasks`). */
  commands?: number;
  helpers?: number;
  monitors?: number;
}

export const NO_BACKGROUND: BackgroundWork = Object.freeze({ workflows: 0, wfWorking: 0, wfTotal: 0, subagents: 0 });

/** Background commands, helpers and monitors known to be running. */
export const tasksRunning = (b: BackgroundWork) => (b.commands ?? 0) + (b.helpers ?? 0) + (b.monitors ?? 0);

export const backgroundActive = (b: BackgroundWork) => b.workflows > 0 || b.subagents > 0 || tasksRunning(b) > 0;

const interned = new Map<string, BackgroundWork>();

/** The same object for the same numbers, so selectors and memo deps stay stable. */
export function backgroundOf(
  workflows: number,
  wfWorking: number,
  wfTotal: number,
  subagents: number,
  tasks?: BackgroundTasks | null,
): BackgroundWork {
  const commands = tasks?.commands ?? 0;
  const helpers = tasks?.helpers ?? 0;
  const monitors = tasks?.monitors ?? 0;
  if (workflows === 0 && subagents === 0 && commands + helpers + monitors === 0) return NO_BACKGROUND;
  const key = `${workflows}/${wfWorking}/${wfTotal}/${subagents}/${commands}/${helpers}/${monitors}`;
  let b = interned.get(key);
  if (!b) {
    b = Object.freeze(
      commands + helpers + monitors > 0
        ? { workflows, wfWorking, wfTotal, subagents, commands, helpers, monitors }
        : { workflows, wfWorking, wfTotal, subagents },
    );
    if (interned.size > 200) interned.clear();
    interned.set(key, b);
  }
  return b;
}

/**
 * What is running, from the agent's launched Workflow runs (their latest reports) and the count of
 * background sub-agents that may still run. A run counts only when its report says `running`: not
 * yet read, quiet ("unknown") and finished runs are not claimed.
 */
export function computeBackground(
  agentId: string,
  calls: readonly WorkflowCall[],
  entries: Readonly<Record<string, WorkflowEntry | undefined>>,
  subagents: number,
  tasks?: BackgroundTasks | null,
): BackgroundWork {
  let workflows = 0;
  let working = 0;
  let total = 0;
  for (const c of calls) {
    const p = entries[workflowKey(agentId, c.toolCallId)]?.progress;
    if (p?.state !== "running") continue;
    workflows += 1;
    total += p.agents.length;
    working += p.agents.filter((a) => a.status === "working").length;
  }
  return backgroundOf(workflows, working, total, subagents, tasks);
}

/** Whether a run still needs reading: it is not known to be finished or unreadable. */
export const needsWatch = (e: WorkflowEntry | undefined) => !(e?.progress?.state === "finished" || e?.failed);

/** "1 command", "2 helpers", "1 command and 1 helper" (core `background::tasks_phrase`); "" when none. */
export function tasksPhrase(b: BackgroundWork): string {
  const parts = [
    [b.commands ?? 0, "command"],
    [b.helpers ?? 0, "helper"],
    [b.monitors ?? 0, "monitor"],
  ]
    .filter(([n]) => (n as number) > 0)
    .map(([n, one]) => pluralize(n as number, one as string));
  if (parts.length <= 1) return parts[0] ?? "";
  return `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
}

/** "1 command is still running" / "2 helpers are still running"; "" when none. */
export function tasksSentence(b: BackgroundWork): string {
  const phrase = tasksPhrase(b);
  if (!phrase) return "";
  return `${phrase} ${tasksRunning(b) === 1 ? "is" : "are"} still running`;
}

/** Short enough for a narrow row: "Workflow 3 of 5 running", "1 command running in the background". */
export function backgroundShort(b: BackgroundWork): string {
  if (b.workflows > 1) return `${b.workflows} workflows running`;
  if (b.workflows === 1) {
    if (b.wfTotal === 0) return "Workflow running";
    return b.wfWorking > 0 ? `Workflow ${b.wfWorking} of ${b.wfTotal} running` : "Workflow wrapping up";
  }
  if (tasksRunning(b) > 0) return `${tasksPhrase(b)} running in the background`;
  if (b.subagents > 0) return `${pluralize(b.subagents, "background agent")} may be running`;
  return "";
}

/** A sidebar row's status line: "Working · 2 in background". Its tooltip says what they are. */
export function backgroundRow(b: BackgroundWork): string {
  const n = b.workflows + tasksRunning(b) + b.subagents;
  return n > 0 ? `Working · ${n} in background` : "";
}

/** The sentence for a tooltip: what finished, and what is still going. */
export function backgroundDetail(b: BackgroundWork): string {
  const parts: string[] = [];
  if (b.workflows > 0) {
    const runs = b.workflows === 1 ? "A workflow is" : `${b.workflows} workflows are`;
    parts.push(
      b.wfTotal > 0
        ? `${runs} still running: ${b.wfWorking} of ${pluralize(b.wfTotal, "agent")} working.`
        : `${runs} still running.`,
    );
  }
  if (tasksRunning(b) > 0) parts.push(`${tasksSentence(b)}.`);
  if (b.subagents > 0)
    parts.push(
      `${pluralize(b.subagents, "background agent")} it launched may still be running (Claude doesn't say when they end).`,
    );
  return parts.length ? `Its turn finished. ${parts.join(" ")}` : "";
}

/** The header pill: names what finished and what did not. "background" is left out ("4 agents may be
 * running", "1 command running") so it fits beside the other controls. */
export const backgroundPill = (b: BackgroundWork) =>
  `Turn finished · ${backgroundShort(b).replace("background agent", "agent").replace(" in the background", "")}`;

/** The chip on a finished turn's summary: "Workflow still running", "1 command still running". */
export function backgroundChip(b: BackgroundWork): string {
  if (b.workflows > 0) return "Workflow still running";
  if (tasksRunning(b) > 0) return `${tasksPhrase(b)} still running`;
  return "Background agents may still run";
}

/** Said after a finished turn once the work that outlived it has ended too: "Done in 48s · background work finished". */
export const BACKGROUND_FINISHED = "background work finished";

/** The message box's note under a finished turn: "A workflow is still running", "1 command is still running". */
export function backgroundNote(b: BackgroundWork): string | null {
  if (!backgroundActive(b)) return null;
  if (b.workflows > 0) return "A workflow is still running";
  if (tasksRunning(b) > 0) return tasksSentence(b);
  return "Background agents may still be running";
}

export type TaskKind = "command" | "helper" | "monitor";

/** A background command, helper or monitor launch, as its tool call's result tells it. */
export interface TaskLaunchCall {
  toolCallId: string;
  kind: TaskKind;
  ts: number;
}

/** Launches older than this are not asked about (core `background::TASK_MAX_AGE_MS`). */
export const TASK_MAX_AGE_MS = 12 * 3600_000;

const COMMAND_LAUNCH_RE = /^(?:```\w*\n)?Command running in background with ID: [\w-]+/;
const HELPER_LAUNCH_RE = /^Async agent launched[^]*\bagentId: [\w-]+/;
const MONITOR_LAUNCH_RE = /^Monitor started \(task [\w-]+/;

/** What a tool result launched in the background, if anything (core `background::launch_of`). */
export function taskLaunchKind(it: TimelineItem): TaskKind | null {
  if (it.kind !== "tool_call" || it.parentToolCallId || it.status === "failed" || it.subagent?.workflow) return null;
  const out = it.output.trimStart();
  if (HELPER_LAUNCH_RE.test(out)) return "helper";
  if (COMMAND_LAUNCH_RE.test(out)) return "command";
  if (MONITOR_LAUNCH_RE.test(out)) return "monitor";
  return null;
}

/** The agent's background task launches from the last 12 hours, newest first: worth asking the core about. */
export function recentTaskLaunches(items: readonly TimelineItem[], now: number): TaskLaunchCall[] {
  const out: TaskLaunchCall[] = [];
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (now - it.ts >= TASK_MAX_AGE_MS) break;
    const kind = taskLaunchKind(it);
    if (kind && it.kind === "tool_call") out.push({ toolCallId: it.toolCallId, kind, ts: it.ts });
  }
  return out;
}

/** Agents with background work, readable without React (the timeline cache keeps their items). */
const activeIds = new Set<string>();
export const hasBackgroundWork = (agentId: string) => activeIds.has(agentId);
export function setBackgroundWork(agentId: string, on: boolean) {
  if (on) activeIds.add(agentId);
  else activeIds.delete(agentId);
}
