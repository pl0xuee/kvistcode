/**
 * "Archive all agents" / "Delete all agents" on a project heading: which agents they touch, what
 * the confirmation says, and how the outcome is reported. Pure, so it can be tested on its own.
 */
import { plural } from "./format";
import { isBusy } from "./meta";
import type { Agent } from "./types";

export type ProjectAction = "archive" | "delete";

export interface ProjectPlan {
  /** The agents the action applies to. */
  targets: Agent[];
  /** Agents in the middle of a turn: left alone, so nothing is cut short. */
  working: Agent[];
}

/** The project's agents an action applies to: not the working ones, and archive skips the archived. */
export function planProjectAction(agents: readonly Agent[], action: ProjectAction): ProjectPlan {
  const targets: Agent[] = [];
  const working: Agent[] = [];
  for (const a of agents) {
    if (action === "archive" && a.archived) continue;
    (isBusy(a.status) ? working : targets).push(a);
  }
  return { targets, working };
}

export function projectConfirm(
  action: ProjectAction,
  project: string,
  plan: ProjectPlan,
): { title: string; body: string; confirmLabel: string } {
  const n = plan.targets.length;
  const left = plan.working.length
    ? ` ${plural(plan.working.length, "working agent is", "working agents are")} left alone.`
    : "";
  if (action === "archive")
    return {
      title: `Archive ${plural(n, "agent")} in ${project}?`,
      body: `They move to Archived, where you can restore them.${left}`,
      confirmLabel: "Archive all",
    };
  return {
    title: `Delete ${plural(n, "agent")} in ${project}?`,
    body: `They and their history are removed from Kvistcode, with their worktrees. An agent with unsaved work is kept.${left}`,
    confirmLabel: "Delete all",
  };
}

/** "Deleted 2 agents. Kept 1 with unsaved work: “Fix login”." */
export function projectOutcome(
  action: ProjectAction,
  done: number,
  kept: readonly Agent[],
  failed: number,
): string {
  const parts = [`${action === "archive" ? "Archived" : "Deleted"} ${plural(done, "agent")}.`];
  if (kept.length)
    parts.push(`Kept ${kept.length} with unsaved work: ${kept.map((a) => `“${a.title}”`).join(", ")}.`);
  if (failed) parts.push(`${plural(failed, "agent")} couldn't be ${action === "archive" ? "archived" : "deleted"}.`);
  return parts.join(" ");
}

/** The server's "Unsaved work: 2 uncommitted changes in the worktree. Delete anyway…", without the label. */
export function unsavedDetail(message: string): string {
  const rest = message.replace(/^Unsaved work:\s*/i, "");
  return rest.charAt(0).toUpperCase() + rest.slice(1);
}
