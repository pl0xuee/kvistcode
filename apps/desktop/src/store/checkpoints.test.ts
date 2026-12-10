// A turn that starts and ends while an agent's first checkpoint load is still running must not
// leave its "Turn diff" hidden: the store loads again once it notices the status moved on.
import { describe, expect, it, vi } from "vitest";
import { seedAgents } from "@/lib/mock-data";
import type { Agent, Checkpoint } from "@/lib/types";

const calls: { id: string; resolve: (r: { available: boolean; checkpoints: Checkpoint[] }) => void }[] = [];
vi.mock("@/lib/api", () => ({
  api: {
    listCheckpoints: (id: string) =>
      new Promise<{ available: boolean; checkpoints: Checkpoint[] }>((resolve) => calls.push({ id, resolve })),
  },
}));

const { useApp } = await import("./app");
const { ensureCheckpoints, useCheckpoints } = await import("./checkpoints");

const agent = (id: string, status: Agent["status"]): Agent => ({ ...seedAgents()[0], id, status, archived: false });
const setStatus = (id: string, status: Agent["status"]) =>
  useApp.setState((s) => ({ agents: { ...s.agents, [id]: agent(id, status) } }));
const checkpoint = (agentId: string, itemId: string): Checkpoint =>
  ({ id: `cp-${itemId}`, agentId, seq: 1, kind: "turn", itemId }) as unknown as Checkpoint;

describe("checkpoints", () => {
  it("loads again when a turn ran during the first load", async () => {
    vi.useFakeTimers();
    try {
      setStatus("a1", "idle");
      ensureCheckpoints("a1");
      expect(calls.map((c) => c.id)).toEqual(["a1"]);
      // The turn begins and ends before the first answer arrives (which predates its checkpoint).
      setStatus("a1", "working");
      setStatus("a1", "idle");
      calls.shift()!.resolve({ available: true, checkpoints: [] });
      await vi.advanceTimersByTimeAsync(0);
      expect(useCheckpoints.getState().byAgent.a1?.byItem).toEqual({});
      await vi.advanceTimersByTimeAsync(250);
      expect(calls.map((c) => c.id)).toEqual(["a1"]);
      calls.shift()!.resolve({ available: true, checkpoints: [checkpoint("a1", "m1")] });
      await vi.advanceTimersByTimeAsync(0);
      expect(useCheckpoints.getState().byAgent.a1?.byItem.m1?.id).toBe("cp-m1");
    } finally {
      vi.useRealTimers();
    }
  });

  it("doesn't load twice when nothing changed during the first load", async () => {
    vi.useFakeTimers();
    try {
      setStatus("a2", "idle");
      ensureCheckpoints("a2");
      calls.shift()!.resolve({ available: true, checkpoints: [] });
      await vi.advanceTimersByTimeAsync(1000);
      expect(calls).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });
});
