import { describe, expect, it } from "vitest";
import { liveStep } from "./liveStep";
import { formatElapsed } from "./thinking";
import { outputChangedAt, toolClock, toolTitle, TOOL_PLACEHOLDER } from "./toolTitle";
import type { TimelineItem, ToolKind, ToolStatus } from "./types";

const call = (over: Partial<{ title: string; toolKind: ToolKind; status: ToolStatus; command: string | null }> = {}) => ({
  title: TOOL_PLACEHOLDER,
  toolKind: "other" as ToolKind,
  status: "in_progress" as ToolStatus,
  command: null as string | null,
  ...over,
});
const item = (over: object = {}) =>
  ({ id: "i", agentId: "a", seq: 1, ts: 1, kind: "tool_call", toolCallId: "t", locations: [], diffs: [], output: "", ...call(), ...over }) as unknown as TimelineItem;
const opts = { starting: false, name: "Claude", subagents: 0, quietMs: 0 };

describe("toolTitle (phone)", () => {
  it("never shows the placeholder", () => {
    expect(toolTitle(call({ toolKind: "execute", command: "sleep 600" }))).toBe("sleep 600");
    expect(toolTitle(call({ toolKind: "execute" }))).toBe("Running a command");
    expect(toolTitle(call({ title: "Terminal", toolKind: "execute" }))).toBe("Running a command");
    expect(toolTitle(call({ status: "completed" }))).toBe("Used a tool");
    expect(toolTitle(call({ title: "Read a.ts" }))).toBe("Read a.ts");
  });
  it("gives the live line words, not Working…", () => {
    expect(liveStep([item({ toolKind: "execute" })], opts)).toEqual({ kind: "command", text: "Running a command" });
    expect(liveStep([item({ toolKind: "execute", command: "make" })], opts)).toEqual({ kind: "command", text: "Running", code: "make" });
    expect(liveStep([item()], opts).text).toBe("Using a tool");
    expect(liveStep([item({ toolKind: "read" })], opts).text).toBe("Reading a file");
  });
  it("times a long run and notices a silence", () => {
    expect(toolClock(0, 0, 10_000, formatElapsed)).toEqual({ elapsed: null, quiet: null });
    expect(toolClock(0, 0, 31_000, formatElapsed).elapsed).toBe("31s");
    expect(toolClock(0, 0, 125_000, formatElapsed).quiet).toBe("no output for 2m");
    expect(outputChangedAt("p1", 3, 10)).toBe(10);
    expect(outputChangedAt("p1", 3, 50)).toBe(10);
    expect(outputChangedAt("p1", 7, 60)).toBe(60);
  });
});
