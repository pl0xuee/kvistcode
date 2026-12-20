import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent } from "@/lib/types";

const baseDrift = vi.fn();
vi.mock("@/lib/api", () => ({ api: { baseDrift: (id: string) => baseDrift(id) } }));

const { refreshDrift, useDrift, DRIFT_FRESH_MS } = await import("./drift");
const { useApp } = await import("./app");
const { useUi } = await import("./ui");
const { updateBranchPrompt } = await import("@/lib/gitResults");

const agent = (id: string, worktree = true) =>
  ({ id, worktree, baseBranch: worktree ? "main" : null, branch: `kvistcode/${id}` }) as unknown as Agent;

describe("base drift", () => {
  beforeEach(() => {
    vi.useRealTimers();
    baseDrift.mockReset().mockResolvedValue({ base: "main", behind: 2, conflicts: [] });
    useDrift.setState({ byAgent: {} });
    useUi.setState({ windowFocused: true });
    useApp.setState({ agents: { a: agent("a"), b: agent("b"), plain: agent("plain", false) } });
  });

  it("asks only for worktree agents, and only while the window is focused", async () => {
    await refreshDrift("plain");
    useUi.setState({ windowFocused: false });
    await refreshDrift("a");
    expect(baseDrift).not.toHaveBeenCalled();
    useUi.setState({ windowFocused: true });
    await refreshDrift("a");
    expect(useDrift.getState().byAgent.a).toEqual({ base: "main", behind: 2, conflicts: [] });
  });

  it("the PR poll looks again only every few minutes; a forced check always does", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    await refreshDrift("b");
    await refreshDrift("b");
    expect(baseDrift).toHaveBeenCalledTimes(1);
    await refreshDrift("b", true);
    expect(baseDrift).toHaveBeenCalledTimes(2);
    vi.setSystemTime(Date.now() + DRIFT_FRESH_MS + 1);
    await refreshDrift("b");
    expect(baseDrift).toHaveBeenCalledTimes(3);
  });

  it("drops the chip once the base has no news, and keeps it when the check fails", async () => {
    await refreshDrift("a", true);
    baseDrift.mockRejectedValueOnce(new Error("git broke"));
    await refreshDrift("a", true);
    expect(useDrift.getState().byAgent.a).toBeDefined();
    baseDrift.mockResolvedValueOnce(null);
    await refreshDrift("a", true);
    expect(useDrift.getState().byAgent.a).toBeUndefined();
  });

  it("the update prompt names the base, the branch and any conflicts", () => {
    const p = updateBranchPrompt(agent("a"), { base: "main", behind: 3, conflicts: ["prisma/schema.prisma"] });
    expect(p).toContain("main has moved on by 3 commits");
    expect(p).toContain("- prisma/schema.prisma");
    expect(p).toContain("merge main into kvistcode/a");
    expect(updateBranchPrompt(agent("a"), { base: "main", behind: 1, conflicts: [] })).not.toContain("conflicts with");
  });
});
