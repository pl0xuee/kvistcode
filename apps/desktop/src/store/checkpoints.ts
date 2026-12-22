// Checkpoints (rewind points) per agent, shared by every message bubble. Fetched on demand
// and refreshed when the agent's status changes (a checkpoint is taken as each turn begins).
import { create } from "zustand";
import { api } from "@/lib/api";
import type { Checkpoint, TimelineItem } from "@/lib/types";
import { isRemoved, onAgentRemoved, useApp } from "./app";

interface Entry {
  available: boolean;
  /** Turn checkpoints by the id of the user message they precede. */
  byItem: Record<string, Checkpoint>;
}

export const useCheckpoints = create<{ byAgent: Record<string, Entry> }>(() => ({ byAgent: {} }));

const known = new Set<string>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();

const loadSeq = new Map<string, number>();

async function load(agentId: string) {
  const seq = (loadSeq.get(agentId) ?? 0) + 1;
  loadSeq.set(agentId, seq);
  const firstLoad = !known.has(agentId);
  if (firstLoad) movedWhileLoading.delete(agentId);
  // What the watcher below compares with once this agent is known: the state this answer reflects.
  const sent = useApp.getState();
  const sentStatus = sent.agents[agentId]?.status;
  const sentPrompt = newestPrompt(sent.items[agentId]);
  try {
    const list = await api.listCheckpoints(agentId);
    if (loadSeq.get(agentId) !== seq) return; // a newer load superseded this one
    if (isRemoved(agentId)) return; // deleted while loading
    const byItem: Record<string, Checkpoint> = {};
    for (const c of list.checkpoints) if (c.kind === "turn" && c.itemId) byItem[c.itemId] = c;
    useCheckpoints.setState((s) => ({ byAgent: { ...s.byAgent, [agentId]: { available: list.available, byItem } } }));
    known.add(agentId);
    // Else its first update after this would only be recorded, never compared: a whole quick turn
    // landing in that one update would leave the checkpoint this answer predates unfetched.
    if (firstLoad) {
      if (!(agentId in last) && sentStatus) last[agentId] = sentStatus;
      if (!(agentId in lastPrompt)) lastPrompt[agentId] = sentPrompt;
    }
    // A turn that began (or began and ended) while the first load ran may have a checkpoint
    // the answer predates, and the watcher below only follows known agents: load again.
    if (firstLoad && movedWhileLoading.delete(agentId)) refreshCheckpoints(agentId, 200);
  } catch {
    // Stay unknown so the next ensureCheckpoints retries; the feature just stays hidden meanwhile.
  } finally {
    if (loadSeq.get(agentId) === seq) inflight.delete(agentId);
  }
}

const inflight = new Set<string>();
/** Agents whose status changed while their first load was running. */
const movedWhileLoading = new Set<string>();

/** Start tracking an agent's checkpoints (idempotent; retries after a failed first load). */
export function ensureCheckpoints(agentId: string) {
  if (known.has(agentId) || inflight.has(agentId)) return;
  inflight.add(agentId);
  void load(agentId);
}

export function refreshCheckpoints(agentId: string, delayMs = 0) {
  if (!known.has(agentId) && !inflight.has(agentId)) return;
  const prev = timers.get(agentId);
  if (prev) clearTimeout(prev);
  timers.set(
    agentId,
    setTimeout(() => {
      timers.delete(agentId);
      void load(agentId);
    }, delayMs),
  );
}

/**
 * The newest user message's and turn summary's ids; undefined when the timeline isn't loaded.
 * A new message means a turn began, a new summary that one ended (its checkpoint is in by then):
 * a quick turn's "working" and "idle" can land in one batch of events, so its status looks unchanged.
 */
function newestPrompt(list: readonly TimelineItem[] | undefined): string | null | undefined {
  if (!list) return undefined;
  let prompt: string | null = null;
  let summary: string | null = null;
  for (let i = list.length - 1; i >= 0 && (prompt === null || summary === null); i--) {
    if (prompt === null && list[i].kind === "user_message") prompt = list[i].id;
    if (summary === null && list[i].kind === "turn_summary") summary = list[i].id;
  }
  return `${prompt}|${summary}`;
}
/** A turn began or ended since `before` (see newestPrompt). */
const promptMoved = (before: string | null | undefined, now: string | null | undefined) =>
  before !== undefined && now !== undefined && before !== now;

let last: Record<string, string> = {};
let lastPrompt: Record<string, string | null | undefined> = {};
useApp.subscribe((s, prev) => {
  for (const id of inflight) {
    if (known.has(id)) continue;
    if (
      s.agents[id]?.status !== prev.agents[id]?.status ||
      (s.items[id] !== prev.items[id] && promptMoved(newestPrompt(prev.items[id]), newestPrompt(s.items[id])))
    ) {
      movedWhileLoading.add(id);
    }
  }
  const next: Record<string, string> = {};
  const nextPrompt: Record<string, string | null | undefined> = {};
  for (const id of known) {
    const a = s.agents[id];
    if (!a) {
      known.delete(id);
      continue;
    }
    next[id] = a.status;
    nextPrompt[id] = s.items[id] === prev.items[id] && id in lastPrompt ? lastPrompt[id] : newestPrompt(s.items[id]);
    if ((last[id] !== undefined && last[id] !== a.status) || promptMoved(lastPrompt[id], nextPrompt[id])) {
      // Taken right after a turn begins; refresh then and again once it has settled.
      refreshCheckpoints(id, a.status === "working" ? 1500 : 200);
    }
  }
  last = next;
  lastPrompt = nextPrompt;
});

// An agent deleted for real takes its rewind points with it (a pending, undoable delete keeps them).
onAgentRemoved((id) => {
  const t = timers.get(id);
  if (t) clearTimeout(t);
  timers.delete(id);
  loadSeq.delete(id);
  inflight.delete(id);
  movedWhileLoading.delete(id);
  known.delete(id);
  delete last[id];
  delete lastPrompt[id];
  useCheckpoints.setState((s) => {
    if (!(id in s.byAgent)) return s;
    const { [id]: _gone, ...byAgent } = s.byAgent;
    return { byAgent };
  });
});
