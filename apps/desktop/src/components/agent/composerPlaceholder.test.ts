import { describe, expect, it } from "vitest";
import { composerPlaceholder, type PlaceholderState } from "./composerPlaceholder";

const base: PlaceholderState = {
  name: "Claude",
  status: "idle",
  waiting: null,
  deliver: true,
  queued: 0,
  background: false,
  justDone: false,
  commands: true,
};
const say = (s: Partial<PlaceholderState>) => composerPlaceholder({ ...base, ...s });

describe("composerPlaceholder", () => {
  it("asks for feedback on a pending plan", () => {
    expect(say({ status: "needs_permission", waiting: "plan" })).toBe("Approve the plan above, or type feedback…");
  });
  it("uses the approval words of the dock", () => {
    expect(say({ status: "needs_permission", waiting: "approval" })).toBe("Allow or deny above, or type a message…");
    expect(say({ status: "needs_permission", waiting: "question", deliver: false })).toBe(
      "Answer above, or queue a message…",
    );
  });
  it("doesn't repeat the background work the line above shows", () => {
    expect(say({ background: true, justDone: true })).toBe("Reply, or start something new…");
  });
  it("offers a stopped or interrupted agent its message box", () => {
    expect(say({ status: "stopped" })).toBe("Message Claude to start it again…");
    expect(say({ status: "interrupted" })).toBe("Resume above, or send new instructions…");
  });
  it("names the agent while it works and when idle", () => {
    expect(say({ status: "working", queued: 2, deliver: false })).toBe(
      "Claude is working. Queue another message…  ↑ edits the last queued one",
    );
    expect(say({ commands: false })).toBe("Message Claude…  @ to mention files");
  });
});

describe("composerPlaceholder in a tile that isn't focused", () => {
  const base = {
    name: "Claude",
    status: "idle" as const,
    waiting: null,
    deliver: true,
    queued: 0,
    background: false,
    justDone: false,
    commands: true,
    brief: true,
  };
  it("fits one short line", () => {
    expect(composerPlaceholder(base)).toBe("Message Claude…");
    expect(composerPlaceholder({ ...base, status: "working" })).toBe("Type a follow-up…");
    expect(composerPlaceholder({ ...base, status: "working", deliver: false, queued: 2 })).toBe("Queue a follow-up…");
    expect(composerPlaceholder({ ...base, status: "needs_permission", waiting: "approval" })).toBe(
      "Allow or deny above…",
    );
  });
  it("keeps what is already short", () => {
    expect(composerPlaceholder({ ...base, status: "needs_permission", waiting: "plan" })).toBe(
      "Approve the plan above, or type feedback…",
    );
    expect(composerPlaceholder({ ...base, justDone: true })).toBe("Done. Reply, or start something new…");
  });
});
