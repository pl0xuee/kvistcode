import { pluralize } from "@/lib/format";

export interface DockProgress {
  /** The pinned plan: steps done, in total, and the one in progress. */
  plan: { done: number; total: number; current: string | null } | null;
  workflow: boolean;
  /** Sub-agents still running. */
  subagents: number;
  queued: number;
}

/** How many progress rows the dock would show; a tile that isn't focused folds two or more into one line. */
export const progressRows = (p: DockProgress) =>
  (p.plan ? 1 : 0) + (p.workflow ? 1 : 0) + (p.subagents > 0 ? 1 : 0) + (p.queued > 0 ? 1 : 0);

/** The one line: "3/5 Run the auth test suite · Workflow running · 2 queued". */
export function dockSummary(p: DockProgress): string {
  const parts: string[] = [];
  if (p.plan) parts.push(`${p.plan.done}/${p.plan.total}${p.plan.current ? ` ${p.plan.current}` : ""}`);
  if (p.workflow) parts.push("Workflow running");
  if (p.subagents > 0) parts.push(`${pluralize(p.subagents, "sub-agent")} working`);
  if (p.queued > 0) parts.push(`${p.queued} queued`);
  return parts.join(" · ");
}
