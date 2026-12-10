import { describe, expect, it } from "vitest";
import { planProjectAction, projectConfirm, projectOutcome, unsavedDetail } from "./projectActions";
import type { Agent } from "./types";

const agent = (id: string, extra: Partial<Agent> = {}) => ({ id, title: id.toUpperCase(), status: "idle", archived: false, ...extra }) as Agent;

describe("which agents a project action applies to", () => {
  const list = [
    agent("a"),
    agent("b", { status: "working" }),
    agent("c", { status: "starting" }),
    agent("d", { status: "needs_permission" }),
    agent("e", { status: "stopped" }),
    agent("f", { status: "error", archived: true }),
  ];

  it("leaves working agents alone", () => {
    const plan = planProjectAction(list, "delete");
    expect(plan.targets.map((a) => a.id)).toEqual(["a", "e", "f"]);
    expect(plan.working.map((a) => a.id)).toEqual(["b", "c", "d"]);
  });

  it("archive skips agents already archived", () => {
    expect(planProjectAction(list, "archive").targets.map((a) => a.id)).toEqual(["a", "e"]);
  });

  it("an empty project has nothing to do", () => {
    expect(planProjectAction([], "delete")).toEqual({ targets: [], working: [] });
  });
});

describe("what the confirmation says", () => {
  it("counts the agents and names the project", () => {
    const c = projectConfirm("delete", "test", { targets: [agent("a"), agent("b")], working: [] });
    expect(c.title).toBe("Delete 2 agents in test?");
    expect(c.confirmLabel).toBe("Delete all");
    expect(c.body).toContain("unsaved work is kept");
    expect(c.body).not.toContain("left alone");
  });

  it("says which are left alone", () => {
    const c = projectConfirm("archive", "web", { targets: [agent("a")], working: [agent("b")] });
    expect(c.title).toBe("Archive 1 agent in web?");
    expect(c.body).toContain("1 working agent is left alone.");
    expect(projectConfirm("archive", "web", { targets: [agent("a")], working: [agent("b"), agent("c")] }).body).toContain(
      "2 working agents are left alone.",
    );
  });
});

describe("the outcome", () => {
  it("reports what was done and which were kept", () => {
    expect(projectOutcome("delete", 2, [], 0)).toBe("Deleted 2 agents.");
    expect(projectOutcome("delete", 1, [agent("x", { title: "Fix login" })], 0)).toBe(
      "Deleted 1 agent. Kept 1 with unsaved work: “Fix login”.",
    );
    expect(projectOutcome("archive", 3, [], 1)).toBe("Archived 3 agents. 1 agent couldn't be archived.");
  });

  it("drops the label from the server's unsaved-work message", () => {
    expect(unsavedDetail("Unsaved work: 2 uncommitted changes in the worktree. Delete anyway to discard them.")).toBe(
      "2 uncommitted changes in the worktree. Delete anyway to discard them.",
    );
    expect(unsavedDetail("the worktree's status couldn't be read")).toBe("The worktree's status couldn't be read");
  });
});
