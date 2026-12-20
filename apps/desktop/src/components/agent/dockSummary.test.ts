import { describe, expect, it } from "vitest";
import { dockSummary, progressRows } from "./dockSummary";

const none = { plan: null, workflow: false, subagents: 0, queued: 0 };

describe("dockSummary", () => {
  it("joins what is in progress into one line", () => {
    const p = {
      plan: { done: 3, total: 5, current: "Run the auth test suite" },
      workflow: false,
      subagents: 0,
      queued: 2,
    };
    expect(progressRows(p)).toBe(2);
    expect(dockSummary(p)).toBe("3/5 Run the auth test suite · 2 queued");
  });
  it("names workflows and sub-agents", () => {
    const p = { ...none, plan: { done: 0, total: 5, current: null }, workflow: true, subagents: 3 };
    expect(progressRows(p)).toBe(3);
    expect(dockSummary(p)).toBe("0/5 · Workflow running · 3 sub-agents working");
    expect(dockSummary({ ...none, subagents: 1 })).toBe("1 sub-agent working");
  });
  it("counts nothing when nothing runs", () => {
    expect(progressRows(none)).toBe(0);
    expect(dockSummary(none)).toBe("");
  });
});
