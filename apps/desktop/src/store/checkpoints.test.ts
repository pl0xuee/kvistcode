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

// Events are applied a frame at a time: a quick turn's "working" and "idle" can land in the same
// update, so the status looks unchanged. Its new message still brings the turn's checkpoint in.
describe("checkpoints after a turn inside one batch", () => {
  const prompt = (agentId: string, id: string, seq: number) =>
    ({ id, agentId, seq, ts: seq, kind: "user_message", text: "hi" }) as const;
  it("loads again when a new message arrived but the status didn't move", async () => {
    vi.useFakeTimers();
    try {
      setStatus("a3", "idle");
      useApp.setState((s) => ({ items: { ...s.items, a3: [prompt("a3", "m1", 1)] } }));
      ensureCheckpoints("a3");
      calls.shift()!.resolve({ available: true, checkpoints: [checkpoint("a3", "m1")] });
      await vi.advanceTimersByTimeAsync(0);
      // A streaming update that adds no message: no load.
      useApp.setState((s) => ({ items: { ...s.items, a3: [...s.items.a3] } }));
      await vi.advanceTimersByTimeAsync(1000);
      expect(calls).toEqual([]);
      // The whole turn in one update: a new message, the status idle as before.
      useApp.setState((s) => ({ items: { ...s.items, a3: [...s.items.a3, prompt("a3", "m2", 2)] } }));
      await vi.advanceTimersByTimeAsync(250);
      expect(calls.map((c) => c.id)).toEqual(["a3"]);
      calls.shift()!.resolve({ available: true, checkpoints: [checkpoint("a3", "m1"), checkpoint("a3", "m2")] });
      await vi.advanceTimersByTimeAsync(0);
      expect(useCheckpoints.getState().byAgent.a3?.byItem.m2?.id).toBe("cp-m2");
    } finally {
      vi.useRealTimers();
    }
  });
});

// The first load can start as the prompt shows (its checkpoint still being taken) and the whole
// turn then land in one batch, status unchanged: the turn's summary still brings the checkpoint in.
describe("checkpoints when a turn ends during the first load", () => {
  const prompt = (agentId: string, id: string, seq: number) =>
    ({ id, agentId, seq, ts: seq, kind: "user_message", text: "hi" }) as const;
  const summary = (agentId: string, id: string, seq: number) =>
    ({
      id,
      agentId,
      seq,
      ts: seq,
      kind: "turn_summary",
      durationMs: 0,
      files: [] as string[],
      toolCalls: 1,
      commands: 0,
      costUsd: 0,
      tokens: 0,
    }) as const;
  it("loads again when a turn summary arrived but the status didn't move", async () => {
    vi.useFakeTimers();
    try {
      setStatus("a4", "idle");
      useApp.setState((s) => ({ items: { ...s.items, a4: [prompt("a4", "m1", 1)] } }));
      ensureCheckpoints("a4");
      expect(calls.map((c) => c.id)).toEqual(["a4"]);
      // The turn runs and ends in one update while the first load is out.
      useApp.setState((s) => ({ items: { ...s.items, a4: [...s.items.a4, summary("a4", "t1", 2)] } }));
      calls.shift()!.resolve({ available: true, checkpoints: [] });
      await vi.advanceTimersByTimeAsync(250);
      expect(calls.map((c) => c.id)).toEqual(["a4"]);
      calls.shift()!.resolve({ available: true, checkpoints: [checkpoint("a4", "m1")] });
      await vi.advanceTimersByTimeAsync(0);
      expect(useCheckpoints.getState().byAgent.a4?.byItem.m1?.id).toBe("cp-m1");
    } finally {
      vi.useRealTimers();
    }
  });
});

// The first update after the first load is compared with the state that load was asked in, so a
// quick turn landing in exactly that update still brings its checkpoint in.
describe("checkpoints when a turn lands right after the first load", () => {
  const prompt = (agentId: string, id: string, seq: number) =>
    ({ id, agentId, seq, ts: seq, kind: "user_message", text: "hi" }) as const;
  const summary = (agentId: string, id: string, seq: number) =>
    ({
      id,
      agentId,
      seq,
      ts: seq,
      kind: "turn_summary",
      durationMs: 0,
      files: [] as string[],
      toolCalls: 1,
      commands: 0,
      costUsd: 0,
      tokens: 0,
    }) as const;
  it("loads again when the first update after the load holds the whole turn", async () => {
    vi.useFakeTimers();
    try {
      setStatus("a5", "idle");
      useApp.setState((s) => ({ items: { ...s.items, a5: [prompt("a5", "m1", 1)] } }));
      ensureCheckpoints("a5");
      calls.shift()!.resolve({ available: true, checkpoints: [] });
      await vi.advanceTimersByTimeAsync(0);
      useApp.setState((s) => ({ items: { ...s.items, a5: [...s.items.a5, summary("a5", "t1", 2)] } }));
      await vi.advanceTimersByTimeAsync(250);
      expect(calls.map((c) => c.id)).toEqual(["a5"]);
      calls.shift()!.resolve({ available: true, checkpoints: [checkpoint("a5", "m1")] });
      await vi.advanceTimersByTimeAsync(0);
      expect(useCheckpoints.getState().byAgent.a5?.byItem.m1?.id).toBe("cp-m1");
    } finally {
      vi.useRealTimers();
    }
  });
});
