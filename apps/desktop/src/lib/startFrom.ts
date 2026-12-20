// The "Start from" choices of a new worktree agent (CreateAgentRequest.baseRef).
import type { StartPoints } from "./types";

/** `baseRef` for the project's default branch, fetched first (the core's BASE_DEFAULT_BRANCH). */
export const START_DEFAULT = ":default";

export interface StartChoice {
  /** The `baseRef` it stands for; null is what the project folder has checked out. */
  value: string | null;
  label: string;
  description: string;
}

/**
 * What the picker offers: the folder's current branch, the default branch, and, when `branches` is
 * set (a single agent started by hand), each other branch, checked out as it is. A saved choice that
 * isn't offered any more (a branch since deleted) stays in the list so it shows as chosen.
 */
export function startChoices(points: StartPoints, branches: boolean, value: string | null): StartChoice[] {
  const out: StartChoice[] = [
    {
      value: null,
      label: points.current ?? "Current commit",
      description: "What the project folder has checked out",
    },
  ];
  if (points.defaultBranch) {
    out.push({ value: START_DEFAULT, label: `Latest ${points.defaultBranch}`, description: "Fetched first" });
  }
  if (branches) {
    for (const b of points.branches) {
      if (b === points.current) continue;
      out.push({ value: b, label: b, description: "Works on this branch as it is" });
    }
  }
  if (value !== null && !out.some((c) => c.value === value)) {
    out.push({
      value,
      label: value === START_DEFAULT ? "Latest default branch" : value,
      description: value === START_DEFAULT ? "Fetched first" : "Works on this branch as it is",
    });
  }
  return out;
}

/** True for a `baseRef` naming an existing branch (only one agent can have a branch checked out). */
export function isBranchRef(value: string | null | undefined): value is string {
  return !!value && value !== START_DEFAULT;
}
