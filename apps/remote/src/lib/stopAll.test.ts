import { describe, expect, it } from "vitest";
import { stopAllBody, stoppable } from "./stopAll";
import type { Agent } from "./types";

const agent = (over: Partial<Agent>): Agent => ({ id: "a", running: true, archived: false, status: "idle", ...over }) as Agent;

describe("stopAllBody", () => {
  it("counts working and idle agents", () => {
    const list = [agent({ status: "working" }), agent({ status: "needs_permission" }), agent({ status: "starting" }), ...Array.from({ length: 6 }, () => agent({}))];
    expect(stopAllBody(list)).toBe("Ends 3 working and 6 idle agents' processes. Conversations are kept.");
  });

  it("leaves out a kind there's none of, and says one process for one agent", () => {
    expect(stopAllBody([agent({ status: "working" }), agent({ status: "working" })])).toBe("Ends 2 working agents' processes. Conversations are kept.");
    expect(stopAllBody([agent({})])).toBe("Ends 1 idle agent's process. Conversations are kept.");
  });
});

describe("stoppable", () => {
  it("is the running agents that aren't archived or stopped", () => {
    const list = [agent({ id: "1" }), agent({ id: "2", running: false }), agent({ id: "3", archived: true }), agent({ id: "4", status: "stopped" })];
    expect(stoppable(list).map((a) => a.id)).toEqual(["1"]);
  });
});
