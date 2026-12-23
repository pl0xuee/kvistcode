/** Pure helpers behind the composer: pending-prompt reconciliation and the "/" command picker. */
import { commandRank } from "@shared/slashCommands";
import type { PendingPrompt } from "./store";
import type { Agent, QueuedPrompt, RemoteEvent, SlashCommand, TimelineItem } from "./types";

const same = (a: string, b: string) => a.trim() === b.trim();

/**
 * Drop optimistic prompts the server has confirmed: either it appeared in the
 * timeline (it ran) or in the agent's queue (it's waiting behind a turn).
 * Returns the same array when nothing changed.
 */
export function reconcilePending<P extends Pick<PendingPrompt, "text" | "failed" | "sent" | "afterSeq">>(pending: P[], items: TimelineItem[], queue: QueuedPrompt[] | undefined): P[] {
  if (!pending.length) return pending;
  const remaining = pending.slice();
  for (const m of items) {
    if (m.kind !== "user_message") continue;
    const idx = remaining.findIndex((p) => !p.failed && p.afterSeq < m.seq && same(p.text, m.text));
    if (idx >= 0) remaining.splice(idx, 1);
  }
  for (const q of queue ?? []) {
    const idx = remaining.findIndex((p) => p.sent && !p.failed && same(p.text, q.text));
    if (idx >= 0) remaining.splice(idx, 1);
  }
  return remaining.length === pending.length ? pending : remaining;
}

/**
 * A message sent to wait behind the turn is shown where it will wait: in the queue above the box, not as a
 * bubble in the conversation that hops down into the queue once Kvistcode confirms it. One that failed stays
 * in the conversation, with its Retry.
 */
export const waitsInQueue = (p: PendingPrompt) => p.mode === "queue" && !p.failed;

/** The optimistic messages the conversation shows (see `waitsInQueue`). Returns the same array when none wait. */
export function conversationPending(pending: PendingPrompt[]): PendingPrompt[] {
  return pending.some(waitsInQueue) ? pending.filter((p) => !waitsInQueue(p)) : pending;
}

/**
 * Queued sends not in the agent's queue yet. The queue usually reaches the phone (live event) before the reply
 * to the send does, so one already there by its text isn't counted twice.
 */
export function queueSending(pending: PendingPrompt[], queue: QueuedPrompt[] | undefined): PendingPrompt[] {
  const waiting = pending.filter(waitsInQueue);
  if (!waiting.length) return waiting;
  const there = (queue ?? []).map((q) => q.text.trim());
  return waiting.filter((p) => {
    const at = there.indexOf(p.text.trim());
    if (at < 0) return true;
    there.splice(at, 1);
    return false;
  });
}

/** The command being typed: text is "/" + name with no whitespace yet. */
export function slashQuery(text: string): string | null {
  const m = /^\/([^\s/]*)$/.exec(text);
  return m ? m[1].toLowerCase() : null;
}

/** Commands matching the query: name prefix first, then substring matches in name or description. */
export function filterCommands(commands: SlashCommand[], query: string, limit = 8): SlashCommand[] {
  const q = query.toLowerCase();
  const prefix: SlashCommand[] = [];
  const initials: SlashCommand[] = [];
  const rest: SlashCommand[] = [];
  for (const c of commands) {
    const name = c.name.replace(/^\//, "").toLowerCase();
    const rank = commandRank(name, q);
    if (rank === 0) prefix.push(c);
    // "rc" finds remote-control, as in Claude Code.
    else if (rank === 1) initials.push(c);
    else if (q && (rank === 2 || (c.description ?? "").toLowerCase().includes(q))) rest.push(c);
  }
  return [...prefix, ...initials, ...rest].slice(0, limit);
}

/** Composer text after picking a command. */
export function insertCommand(cmd: SlashCommand): string {
  return `/${cmd.name.replace(/^\//, "")} `;
}

/**
 * Merge consecutive text deltas for the same field into one when their
 * offsets chain, so a frame's worth of streamed chunks costs one update.
 * Other events keep their order.
 */
export function coalesceDeltas(events: RemoteEvent[]): RemoteEvent[] {
  const out: RemoteEvent[] = [];
  for (const ev of events) {
    const prev = out[out.length - 1];
    if (
      ev.type === "text_delta" &&
      prev?.type === "text_delta" &&
      prev.agentId === ev.agentId &&
      prev.itemId === ev.itemId &&
      prev.field === ev.field &&
      prev.offset + prev.delta.length === ev.offset
    ) {
      out[out.length - 1] = { ...prev, delta: prev.delta + ev.delta };
    } else out.push(ev);
  }
  return out;
}

/**
 * The composer's placeholder in the desktop's wording for each state (waiting
 * on an approval or a question, working, just finished, ready), as candidates
 * from the full desktop sentence down to a short one: a phone's box may only
 * fit the short one. Every busy state ends on the same "Queue a message…".
 * Pick with `pickPlaceholder`.
 */
export function composerPlaceholders(
  agent: Pick<Agent, "status" | "unread" | "availableCommands"> & { steerable?: boolean },
  name: string,
  /** The agent is waiting on a question: typing queues a message, it doesn't answer it. */
  asking = false,
  /** The turn ended but work it launched still runs: "workflow", "agents", or the note itself ("1 command is still running", see lib/background). */
  background: "workflow" | "agents" | (string & {}) | null = null,
): string[] {
  if (asking) return ["Answer above, or queue a message to run after this turn…", "Answer above, or queue a message…", "Answer above, or queue…", "Answer above…"];
  if (agent.status === "needs_permission") {
    return ["Waiting for you above. Queue a message to run after this turn…", "Waiting for you above. Queue a message…", "Queue a message…"];
  }
  if ((agent.status === "working" || agent.status === "starting") && agent.steerable) {
    // The server hands it to the running turn: it reads it at its next step.
    return [`${name} is working. Type a follow-up: it reads it at its next step…`, `${name} is working. Type a follow-up…`, "Type a follow-up…"];
  }
  if (agent.status === "working" || agent.status === "starting") {
    return [`${name} is working. Queue a follow-up message…`, `${name} is working. Queue a message…`, "Queue a message…"];
  }
  if (agent.status === "idle" && background) {
    const note =
      background === "workflow" ? "A workflow is still running" : background === "agents" ? "Background agents may still be running" : background;
    return [`Turn finished. ${note}. Reply, or start something new…`, `Turn finished. ${note}…`, "Turn finished. Reply…", "Reply…"];
  }
  if (agent.status === "idle" && agent.unread) return ["Done. Reply, or start something new…", "Done. Reply…"];
  return (agent.availableCommands?.length ?? 0) > 0 ? [`Message ${name}…  / for commands`, `Message ${name}…`] : [`Message ${name}…`];
}

/** The longest candidate that fits on one line (the shortest if none does). */
export function pickPlaceholder(candidates: string[], fits: (text: string) => boolean): string {
  return candidates.find(fits) ?? candidates[candidates.length - 1];
}

/**
 * "Resume queue" beside a paused queue. Not while the agent is held at a spending or turn limit: the hold card
 * is the one way on ("Continue once" runs the queue, "Raise" lifts the limit), and resuming from here would run
 * the head of the queue past the limit without saying so.
 */
export function showResumeQueue(agent: Pick<Agent, "queuePaused" | "budgetHold">): boolean {
  return agent.queuePaused === true && !agent.budgetHold;
}

/** How long Send stays in place (disabled) after a send, so a second tap can't land on Stop. */
export const SEND_HOLD_MS = 1000;
/** Stop takes two taps: the first arms it for this long. */
export const STOP_ARM_MS = 3000;
/** A second tap sooner than this after arming is the same press bouncing, not a confirmation. */
const STOP_CONFIRM_MIN_MS = 350;

/**
 * The round button beside the box: Send, or Stop while the agent works and the box is empty.
 * Right after a send it stays Send (disabled) for `SEND_HOLD_MS`: the agent turns busy within
 * milliseconds, and a quick second tap would otherwise stop the turn it just started.
 */
export function submitButton(busy: boolean, canSend: boolean, sentAt: number | null, now: number): "send" | "stop" {
  if (!busy || canSend) return "send";
  return sentAt !== null && now - sentAt < SEND_HOLD_MS ? "send" : "stop";
}

/** What a tap on Stop does: the first arms it, a second one while armed stops the turn. */
export function stopTap(armedAt: number | null, now: number): "arm" | "ignore" | "stop" {
  if (armedAt === null || now - armedAt >= STOP_ARM_MS) return "arm";
  return now - armedAt < STOP_CONFIRM_MIN_MS ? "ignore" : "stop";
}
