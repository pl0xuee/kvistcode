import type { Agent } from "./types";

/** How many runs a schedule or trigger lists. */
export const RUNS_SHOWN = 10;

const BUSY = new Set<Agent["status"]>(["starting", "working", "needs_permission"]);

/** The agents a schedule started, newest first. */
export function scheduleRuns(agents: Record<string, Agent>, scheduleId: string): Agent[] {
  return Object.values(agents)
    .filter((a) => a.scheduleId === scheduleId)
    .sort((a, b) => b.createdAt - a.createdAt)
    .slice(0, RUNS_SHOWN);
}

/** The agents a trigger started that still exist, in the trigger's order (newest first). */
export function triggerRuns(agents: Record<string, Agent>, ids: readonly string[] | undefined): Agent[] {
  const out: Agent[] = [];
  for (const id of ids ?? []) {
    const agent = agents[id];
    if (agent) out.push(agent);
    if (out.length === RUNS_SHOWN) break;
  }
  return out;
}

/** Seconds from start to the agent's last activity; null while it still works. */
export function runSeconds(agent: Pick<Agent, "status" | "createdAt" | "lastActivityAt">): number | null {
  if (BUSY.has(agent.status)) return null;
  return Math.max(0, Math.round((agent.lastActivityAt - agent.createdAt) / 1000));
}
