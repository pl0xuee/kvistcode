import { describe, expect, it } from "vitest";
import { reviewNeedsSaying } from "./autoReview";
import { nearLimit, type BudgetMeter } from "./budgetMeters";
import type { AutoReviewFinding, AutoReviewState } from "./types";

// What an agent's header still says now that it is one quiet line: the budget only near a limit, the
// review only while it runs or when it found something critical (everything else is in the details card).

const meter = (level: BudgetMeter["level"]): BudgetMeter => ({
  scope: "agent",
  metric: "cost",
  spent: 1,
  cap: 2,
  pct: 50,
  level,
  blind: false,
});

describe("nearLimit", () => {
  it("shows the header meter only at warn or hit", () => {
    expect(nearLimit(null, false)).toBe(false);
    expect(nearLimit(meter("under"), false)).toBe(false);
    expect(nearLimit(meter("warn"), false)).toBe(true);
    expect(nearLimit(meter("hit"), false)).toBe(true);
  });
  it("shows it while the agent waits at a limit, whatever the meter says", () => {
    expect(nearLimit(null, true)).toBe(true);
    expect(nearLimit(meter("under"), true)).toBe(true);
  });
});

const finding = (severity: AutoReviewFinding["severity"]): AutoReviewFinding =>
  ({ id: severity, severity, path: "src/a.ts", line: 1 }) as AutoReviewFinding;

const review = (status: AutoReviewState["status"], findings: AutoReviewFinding[] = []): AutoReviewState => ({
  status,
  reviewerProvider: "codex",
  reviewerModel: null,
  summary: "",
  findings,
  checkedAt: 0,
  autoFixSent: false,
  error: null,
});

describe("reviewNeedsSaying", () => {
  it("says a running review", () => {
    expect(reviewNeedsSaying(review("running"))).toBe(true);
  });
  it("says findings only when one is critical", () => {
    expect(reviewNeedsSaying(review("findings", [finding("critical"), finding("warning")]))).toBe(true);
    expect(reviewNeedsSaying(review("findings", [finding("warning"), finding("suggestion")]))).toBe(false);
  });
  it("leaves a pass or a failed run to the details card", () => {
    expect(reviewNeedsSaying(review("passed"))).toBe(false);
    expect(reviewNeedsSaying(review("failed", [finding("critical")]))).toBe(false);
  });
});
