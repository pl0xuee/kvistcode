import type { AutoReviewState } from "./types";

/**
 * Whether an agent's header says its cross-provider review: while it runs, or when it found something
 * critical. A pass, a failure or minor findings are in the details card.
 */
export function reviewNeedsSaying(state: AutoReviewState): boolean {
  return (
    state.status === "running" ||
    (state.status === "findings" && state.findings.some((f) => f.severity === "critical"))
  );
}
