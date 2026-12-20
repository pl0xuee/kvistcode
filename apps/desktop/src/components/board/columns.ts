import { needsAttention } from "@/lib/agents";
import type { Agent, PrStatus } from "@/lib/types";

/** The board's agent columns. Backlog (saved cards) is not an agent state and lives in the database. */
export type AgentColumn = "working" | "review" | "done" | "merged";

const QUIET: Agent["status"][] = ["idle", "stopped", "interrupted"];

/** How long merged work stays on the board before "Show older" hides it. */
export const MERGED_RECENT_MS = 14 * 24 * 3600_000;

/** What the board knows about an agent besides the agent itself. */
export interface ColumnFacts {
  pr?: PrStatus;
  /** Work in its worktree that no other branch has yet (its own pushed copy aside); undefined until asked. */
  unmerged?: boolean;
  /** Its turn ended but background work still runs. */
  background?: boolean;
}

/**
 * Which column an agent sits in, from its real state (no status of its own):
 *  - merged: its pull request merged, or Kvistcode merged its branch (archived or not),
 *  - review: it needs you (the Needs you queue), or it is quiet with work to ship: an open pull
 *    request, or work in its worktree that isn't merged anywhere yet ("No PR yet"),
 *  - working: running, or quiet with background work still going,
 *  - done: quiet with nothing to ship.
 * An archived agent that never merged is off the board. A quiet worktree agent not yet asked about
 * counts as having work, so its card doesn't jump to review a moment later.
 */
export function columnOf(a: Agent, facts: ColumnFacts = {}): AgentColumn | null {
  const info = facts.pr?.state === "ok" ? facts.pr.pr : null;
  if (info?.state === "merged" || a.mergedAt) return "merged";
  if (a.archived) return null;
  if (needsAttention(a) !== null) return "review";
  if (!QUIET.includes(a.status) || facts.background) return "working";
  if (info && (info.state === "open" || info.state === "draft")) return "review";
  if (facts.unmerged ?? a.worktree) return "review";
  return "done";
}

/** When an agent on the Merged column merged, as near as is known. */
export const mergedTime = (a: Agent) => a.mergedAt ?? a.lastActivityAt;

/** The project's agents per column, newest first inside a column. Helper agents are left out. */
export function boardColumns(
  agents: Agent[],
  prs: Record<string, PrStatus>,
  isProject: (a: Agent) => boolean,
  /** Git's answers so far: whether each agent asked about has work to ship. */
  unmerged?: ReadonlyMap<string, boolean>,
  background?: ReadonlySet<string>,
): Record<AgentColumn, Agent[]> {
  const out: Record<AgentColumn, Agent[]> = { working: [], review: [], done: [], merged: [] };
  for (const a of agents) {
    if (!isProject(a) || a.parentId) continue;
    const col = columnOf(a, {
      pr: prs[a.id],
      unmerged: unmerged?.get(a.id),
      background: background?.has(a.id),
    });
    if (col) out[col].push(a);
  }
  for (const list of Object.values(out)) list.sort((x, y) => y.lastActivityAt - x.lastActivityAt);
  out.merged.sort((x, y) => mergedTime(y) - mergedTime(x));
  return out;
}

/** The project's quiet worktree agents the board asks git about (whether they have work to ship). */
export function toAskAbout(agents: Agent[], isProject: (a: Agent) => boolean): Agent[] {
  return agents.filter(
    (a) => isProject(a) && !a.parentId && !a.archived && a.worktree && !a.mergedAt && QUIET.includes(a.status),
  );
}
