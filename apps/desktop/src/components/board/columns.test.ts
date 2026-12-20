import { describe, expect, it } from "vitest";
import { seedAgents } from "@/lib/mock-data";
import type { Agent, PrInfo, PrStatus } from "@/lib/types";
import { boardColumns, columnOf, toAskAbout } from "./columns";

const agent = (over: Partial<Agent>): Agent => ({
  ...seedAgents()[0],
  id: "a",
  archived: false,
  unread: false,
  pendingPermissions: 0,
  rateLimited: false,
  budgetHold: undefined,
  acknowledgedAt: null,
  parentId: null,
  status: "working",
  ...over,
});
const pr = (state: PrInfo["state"]): PrStatus => ({
  state: "ok",
  reason: null,
  fetchedAt: 0,
  pr: {
    number: 1,
    url: "",
    title: "",
    state,
    review: null,
    mergeable: null,
    checks: [],
    summary: { passing: 0, failing: 0, pending: 0, overall: "none" },
  },
});

describe("columnOf", () => {
  it("puts running agents under Working", () => {
    expect(columnOf(agent({ status: "working" }))).toBe("working");
    expect(columnOf(agent({ status: "starting" }))).toBe("working");
  });
  it("keeps a quiet agent with background work under Working", () => {
    expect(columnOf(agent({ status: "idle", worktree: false }), { background: true })).toBe("working");
  });
  it("puts agents that need you under Needs review", () => {
    expect(columnOf(agent({ status: "needs_permission", pendingPermissions: 1 }))).toBe("review");
    expect(columnOf(agent({ status: "idle", unread: true }))).toBe("review");
    expect(columnOf(agent({ status: "error" }))).toBe("review");
  });
  it("keeps a quiet agent with an open pull request in review, but not a busy one", () => {
    expect(columnOf(agent({ status: "idle" }), { pr: pr("open"), unmerged: false })).toBe("review");
    expect(columnOf(agent({ status: "working" }), { pr: pr("draft") })).toBe("working");
  });
  it("puts a quiet agent with work no branch has under review, and one with nothing to ship under Done", () => {
    expect(columnOf(agent({ status: "idle", worktree: true }), { unmerged: true })).toBe("review");
    expect(columnOf(agent({ status: "idle", worktree: true }), { unmerged: false })).toBe("done");
    expect(columnOf(agent({ status: "stopped", worktree: false }))).toBe("done");
    // Not asked yet: a worktree agent counts as having work, so its card doesn't jump.
    expect(columnOf(agent({ status: "idle", worktree: true }))).toBe("review");
  });
  it("puts merged pull requests and merged branches under Merged, archived or not", () => {
    expect(columnOf(agent({}), { pr: pr("merged") })).toBe("merged");
    expect(columnOf(agent({ archived: true }), { pr: pr("merged") })).toBe("merged");
    expect(columnOf(agent({ status: "idle", mergedAt: 5 }))).toBe("merged");
    expect(columnOf(agent({ archived: true, mergedAt: 5 }))).toBe("merged");
  });
  it("leaves an archived agent that never merged off the board", () => {
    expect(columnOf(agent({ archived: true }), { pr: pr("open") })).toBeNull();
    expect(columnOf(agent({ archived: true }))).toBeNull();
  });
});

describe("boardColumns", () => {
  it("keeps to the project, skips helpers and sorts by recent activity", () => {
    const list = [
      agent({ id: "1", lastActivityAt: 1 }),
      agent({ id: "2", lastActivityAt: 5 }),
      agent({ id: "3", parentId: "1" }),
      agent({ id: "4", projectPath: "/elsewhere" }),
    ];
    const cols = boardColumns(list, {}, (a) => a.projectPath !== "/elsewhere");
    expect(cols.working.map((a) => a.id)).toEqual(["2", "1"]);
    expect(cols.review).toEqual([]);
  });
});

describe("boardColumns with what git says", () => {
  it("moves quiet agents by their work and orders merged work by when it merged", () => {
    const list = [
      agent({ id: "w", status: "idle", worktree: true, lastActivityAt: 3 }),
      agent({ id: "x", status: "idle", worktree: true, lastActivityAt: 2 }),
      agent({ id: "m1", status: "idle", mergedAt: 10, lastActivityAt: 1 }),
      agent({ id: "m2", status: "idle", mergedAt: 20, lastActivityAt: 0 }),
    ];
    const cols = boardColumns(
      list,
      {},
      () => true,
      new Map([
        ["w", true],
        ["x", false],
      ]),
    );
    expect(cols.review.map((a) => a.id)).toEqual(["w"]);
    expect(cols.done.map((a) => a.id)).toEqual(["x"]);
    expect(cols.merged.map((a) => a.id)).toEqual(["m2", "m1"]);
  });

  it("asks git only about the project's quiet worktree agents not yet merged", () => {
    const list = [
      agent({ id: "ask", status: "idle", worktree: true }),
      agent({ id: "busy", status: "working", worktree: true }),
      agent({ id: "here", status: "idle", worktree: false }),
      agent({ id: "merged", status: "idle", worktree: true, mergedAt: 1 }),
      agent({ id: "helper", status: "idle", worktree: true, parentId: "ask" }),
      agent({ id: "old", status: "idle", worktree: true, archived: true }),
    ];
    expect(toAskAbout(list, () => true).map((a) => a.id)).toEqual(["ask"]);
  });
});
