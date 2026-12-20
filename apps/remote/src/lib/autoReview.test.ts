import { describe, expect, it } from "vitest";
import { findingPlace, reviewBadge, reviewerLabel, sortFindings } from "./autoReview";
import { triageQueue, triageSections } from "./triage";
import type { Agent, AutoReviewFinding, AutoReviewState } from "./types";

const finding = (id: string, severity: AutoReviewFinding["severity"], line: number | null = 3): AutoReviewFinding => ({
  id,
  severity,
  path: "src/api.ts",
  line,
  title: id,
  body: "",
});

const review = (extra: Partial<AutoReviewState> = {}): AutoReviewState => ({
  status: "findings",
  reviewerProvider: "codex",
  reviewerModel: "gpt-5",
  summary: "",
  findings: [],
  checkedAt: 0,
  autoFixSent: false,
  error: null,
  ...extra,
});

describe("auto-review", () => {
  it("names the reviewer like the desktop", () => {
    expect(reviewerLabel(review())).toBe("Codex · gpt-5");
    expect(reviewerLabel(review({ reviewerProvider: "claude", reviewerModel: null }))).toBe("Claude");
  });
  it("badges each state, red when something is critical", () => {
    expect(reviewBadge(null)).toBeNull();
    expect(reviewBadge(review({ status: "running" }))).toEqual({ label: "Reviewing", tone: "accent" });
    expect(reviewBadge(review({ status: "passed" }))).toEqual({ label: "Reviewed", tone: "ok" });
    expect(reviewBadge(review({ status: "failed" }))).toEqual({ label: "Review failed", tone: "err" });
    expect(reviewBadge(review({ findings: [finding("a", "warning")] }))).toEqual({ label: "1 finding", tone: "warn" });
    expect(reviewBadge(review({ findings: [finding("a", "warning"), finding("b", "critical")] }))).toEqual({ label: "2 findings", tone: "err" });
  });
  it("sorts the most severe first and keeps the reviewer's order within one", () => {
    const list = [finding("s", "suggestion"), finding("w1", "warning"), finding("c", "critical"), finding("w2", "warning")];
    expect(sortFindings(list).map((f) => f.id)).toEqual(["c", "w1", "w2", "s"]);
  });
  it("writes the place as path:line", () => {
    expect(findingPlace(finding("a", "warning", 42))).toBe("src/api.ts:42");
    expect(findingPlace(finding("a", "warning", null))).toBe("src/api.ts");
  });
});

describe("To review", () => {
  const done = (id: string, lastActivityAt: number, autoReviewState: AutoReviewState | null = null) =>
    ({ id, title: id, status: "idle", archived: false, unread: true, rateLimited: false, pendingPermissions: 0, acknowledgedAt: null, lastActivityAt, projectPath: "/w", autoReviewState }) as unknown as Agent;
  it("puts work flagged critical first, the rest by waiting time", () => {
    const queue = triageQueue([
      done("old", 1),
      done("warned", 2, review({ findings: [finding("w", "warning")] })),
      done("critical", 3, review({ findings: [finding("c", "critical")] })),
      done("fixed", 4, review({ status: "passed", findings: [] })),
    ]);
    const toReview = triageSections(queue).find((s) => s.id === "review")!;
    expect(toReview.entries.map((e) => e.agent.id)).toEqual(["critical", "old", "warned", "fixed"]);
  });
});
