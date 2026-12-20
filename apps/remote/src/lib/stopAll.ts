/** "Stop all agents": what the confirmation says it ends. */
import { isBusy } from "./meta";
import type { Agent } from "./types";

/** Agents with a process to end: running, not archived, not already stopped. */
export function stoppable(agents: readonly Agent[]): Agent[] {
  return agents.filter((a) => a.running && !a.archived && a.status !== "stopped");
}

/** "Ends 3 working and 6 idle agents' processes. Conversations are kept." (mid-turn counts as working). */
export function stopAllBody(agents: readonly Pick<Agent, "status">[]): string {
  const working = agents.filter((a) => isBusy(a.status)).length;
  const idle = agents.length - working;
  const which = [working ? `${working} working` : null, idle ? `${idle} idle` : null].filter(Boolean).join(" and ");
  return `Ends ${which} ${agents.length === 1 ? "agent's process" : "agents' processes"}. Conversations are kept.`;
}
