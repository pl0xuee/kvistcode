import { create } from "zustand";
import { api } from "@/lib/api";
import type { BaseDrift } from "@/lib/types";
import { isRemoved, onAgentRemoved, useApp } from "./app";
import { useUi } from "./ui";

interface DriftState {
  /** How far each agent's base has moved on, when last asked (agents with no base, or none yet: absent). */
  byAgent: Record<string, BaseDrift>;
}

export const useDrift = create<DriftState>(() => ({ byAgent: {} }));

const inflight = new Map<string, Promise<void>>();
/** When each agent was last asked: the minute-by-minute PR poll looks again at most this often. */
const checkedAt = new Map<string, number>();
export const DRIFT_FRESH_MS = 5 * 60_000;

/**
 * Asks how far the agent's base branch has moved on. Called only alongside a diff or PR refresh,
 * never on a timer, and not while the window is in the background: the check runs a dry-run merge.
 * Unless `force`d (a diff was just loaded, a branch pushed or updated), it skips an agent asked
 * in the last few minutes. Never throws: a failure keeps what was shown.
 */
export function refreshDrift(agentId: string, force = false): Promise<void> {
  const agent = useApp.getState().agents[agentId];
  if (!agent?.worktree || !agent.baseBranch || !useUi.getState().windowFocused) return Promise.resolve();
  const running = inflight.get(agentId);
  if (running) return running;
  const now = Date.now();
  if (!force && now - (checkedAt.get(agentId) ?? -Infinity) < DRIFT_FRESH_MS) return Promise.resolve();
  checkedAt.set(agentId, now);
  const p = api
    .baseDrift(agentId)
    .then((drift) => {
      if (isRemoved(agentId)) return;
      useDrift.setState((s) => {
        const { [agentId]: _old, ...rest } = s.byAgent;
        return { byAgent: drift ? { ...rest, [agentId]: drift } : rest };
      });
    })
    .catch(() => undefined)
    .finally(() => inflight.delete(agentId));
  inflight.set(agentId, p);
  return p;
}

onAgentRemoved((id) => {
  checkedAt.delete(id);
  useDrift.setState((s) => {
    if (!(id in s.byAgent)) return s;
    const { [id]: _gone, ...byAgent } = s.byAgent;
    return { byAgent };
  });
});
