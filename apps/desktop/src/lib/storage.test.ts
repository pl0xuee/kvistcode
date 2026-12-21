import { describe, expect, it } from "vitest";
import { cleanSummary, diskLine, diskUsedPercent, idleBuildBytes, sortAgents, tempSummary, worktreesLine } from "./storage";
import type { AgentStorage } from "./types";

const row = (id: string, buildBytes: number, bytes: number, busy = false): AgentStorage => ({
  agentId: id,
  title: id,
  project: "p",
  path: `/w/${id}`,
  bytes,
  buildBytes,
  archived: false,
  busy,
  lastActivityAt: 0,
});

describe("storage page wording", () => {
  it("describes the disk", () => {
    expect(diskLine({ free: 41e9, total: 230e9 })).toBe("41.0 GB free of 230.0 GB (82% used)");
    expect(diskUsedPercent({ free: 0, total: 0 })).toBe(0);
    expect(diskUsedPercent({ free: 25, total: 100 })).toBe(75);
  });

  it("lists the most build output first and counts only idle worktrees", () => {
    const list = [row("a", 1e6, 5e6), row("b", 9e9, 1e10, true), row("c", 2e9, 3e9)];
    expect(sortAgents(list).map((r) => r.agentId)).toEqual(["b", "c", "a"]);
    expect(idleBuildBytes(list)).toBe(2e9 + 1e6);
  });

  it("says what a clean did", () => {
    expect(cleanSummary({ freedBytes: 3.2e9, cleaned: 2, skippedBusy: 1 })).toBe(
      "Freed 3.2 GB from 2 worktrees. 1 busy agent left alone.",
    );
    expect(cleanSummary({ freedBytes: 0, cleaned: 0, skippedBusy: 0 })).toBe("Nothing to remove.");
  });

  it("says what clearing temp files did", () => {
    expect(tempSummary({ freedBytes: 2.3e8, cleaned: 3, skippedBusy: 2 })).toBe(
      "Freed 230 MB. 2 running agents left alone.",
    );
    expect(tempSummary({ freedBytes: 0, cleaned: 0, skippedBusy: 1 })).toBe("Nothing to remove. 1 running agent left alone.");
  });
});

describe("the worktrees summary", () => {
  it("says what the worktrees take, and how much of it cleaning would free", () => {
    expect(worktreesLine([])).toBe("No agent has its own worktree.");
    expect(worktreesLine([row("a", 2e9, 3e9), row("b", 9e9, 1e10, true)])).toBe(
      "13.0 GB in 2 worktrees. 2.0 GB of it is build files in idle ones.",
    );
    expect(worktreesLine([row("a", 0, 4e8)])).toBe("400 MB in 1 worktree.");
  });
});
