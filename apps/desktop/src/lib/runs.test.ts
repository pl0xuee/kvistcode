import { describe, expect, it } from "vitest";
import { RUNS_SHOWN, runSeconds, scheduleRuns, triggerRuns } from "./runs";
import type { Agent } from "./types";

const agent = (id: string, over: Partial<Agent> = {}) =>
  ({ id, status: "idle", createdAt: 0, lastActivityAt: 0, scheduleId: null, ...over }) as Agent;

describe("runs", () => {
  it("lists a schedule's agents newest first, up to the limit", () => {
    const agents: Record<string, Agent> = {};
    for (let i = 0; i < RUNS_SHOWN + 3; i++) agents[`a${i}`] = agent(`a${i}`, { scheduleId: "s1", createdAt: i });
    agents.other = agent("other", { scheduleId: "s2", createdAt: 99 });
    agents.manual = agent("manual", { createdAt: 100 });
    const runs = scheduleRuns(agents, "s1");
    expect(runs).toHaveLength(RUNS_SHOWN);
    expect(runs[0].id).toBe(`a${RUNS_SHOWN + 2}`);
    expect(runs.every((r) => r.scheduleId === "s1")).toBe(true);
  });

  it("keeps a trigger's order and drops deleted agents", () => {
    const agents = { a: agent("a"), c: agent("c") };
    expect(triggerRuns(agents, ["c", "b", "a"]).map((a) => a.id)).toEqual(["c", "a"]);
    expect(triggerRuns(agents, undefined)).toEqual([]);
  });

  it("times finished runs and leaves working ones open", () => {
    expect(runSeconds({ status: "idle", createdAt: 1_000, lastActivityAt: 126_400 })).toBe(125);
    expect(runSeconds({ status: "working", createdAt: 1_000, lastActivityAt: 126_400 })).toBeNull();
    expect(runSeconds({ status: "error", createdAt: 5_000, lastActivityAt: 1_000 })).toBe(0);
  });
});
