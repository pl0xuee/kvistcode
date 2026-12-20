/**
 * The automatic review another provider runs after a turn (the desktop's AutoReviewPanel): the badge on
 * fleet rows and the Done card, and the findings at the top of Review. The phone only reads it; sending
 * or dismissing findings goes through the server's commands (lib/commands).
 */
import { PROVIDERS } from "./meta";
import { plural } from "./format";
import type { AutoReviewFinding, AutoReviewSeverity, AutoReviewState } from "./types";

export type ReviewTone = "accent" | "ok" | "warn" | "err";

export const SEVERITY: Record<AutoReviewSeverity, { label: string; tone: ReviewTone | "steel"; rank: number }> = {
  critical: { label: "Critical", tone: "err", rank: 0 },
  warning: { label: "Warning", tone: "warn", rank: 1 },
  suggestion: { label: "Suggestion", tone: "steel", rank: 2 },
};

/** "Codex · gpt-5" (the desktop's reviewerLabel). */
export function reviewerLabel(state: Pick<AutoReviewState, "reviewerProvider" | "reviewerModel">): string {
  const name = PROVIDERS[state.reviewerProvider]?.short ?? state.reviewerProvider;
  return state.reviewerModel ? `${name} · ${state.reviewerModel}` : name;
}

export const criticalCount = (state: Pick<AutoReviewState, "findings">): number => state.findings.filter((f) => f.severity === "critical").length;

/** The short badge: "Reviewing", "Reviewed", "Review failed", "3 findings" (red with a critical one). */
export function reviewBadge(state: AutoReviewState | null | undefined): { label: string; tone: ReviewTone } | null {
  if (!state) return null;
  if (state.status === "running") return { label: "Reviewing", tone: "accent" };
  if (state.status === "passed") return { label: "Reviewed", tone: "ok" };
  if (state.status === "failed") return { label: "Review failed", tone: "err" };
  if (!state.findings.length) return { label: "Reviewed", tone: "ok" };
  return { label: plural(state.findings.length, "finding"), tone: criticalCount(state) > 0 ? "err" : "warn" };
}

/** Most severe first; the reviewer's order within a severity. */
export function sortFindings(findings: readonly AutoReviewFinding[]): AutoReviewFinding[] {
  return findings
    .map((f, i) => ({ f, i }))
    .sort((a, b) => SEVERITY[a.f.severity].rank - SEVERITY[b.f.severity].rank || a.i - b.i)
    .map(({ f }) => f);
}

/** "src/api.ts:42", or just the path. */
export function findingPlace(f: Pick<AutoReviewFinding, "path" | "line">): string {
  return f.line ? `${f.path}:${f.line}` : f.path;
}

/** The reviewer flagged something critical that is still open. */
export function hasCritical(state: AutoReviewState | null | undefined): boolean {
  return !!state && state.status === "findings" && criticalCount(state) > 0;
}
