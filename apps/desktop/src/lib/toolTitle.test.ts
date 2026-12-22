import { describe, expect, it } from "vitest";
import type { TimelineItem, ToolKind, ToolStatus } from "./types";
import { liveStep, formatElapsed } from "@/components/timeline/thinking";
import { outputChangedAt, toolClock, toolTitle, TOOL_PLACEHOLDER } from "./toolTitle";

const call = (over: Partial<{ title: string; toolKind: ToolKind; status: ToolStatus; command: string | null }>) => ({
  title: TOOL_PLACEHOLDER,
  toolKind: "other" as ToolKind,
  status: "in_progress" as ToolStatus,
  command: null,
  ...over,
});

describe("toolTitle", () => {
  it("keeps a real title", () => {
    expect(toolTitle(call({ title: "Read src/a.ts", toolKind: "read" }))).toBe("Read src/a.ts");
  });
  it("never shows the placeholder: the command, else words for the kind", () => {
    expect(toolTitle(call({ toolKind: "execute", command: "npm test\n--watch" }))).toBe("npm test");
    expect(toolTitle(call({ command: "make" }))).toBe("make");
    expect(toolTitle(call({ toolKind: "execute" }))).toBe("Running a command");
    expect(toolTitle(call({ title: "Terminal", toolKind: "execute" }))).toBe("Running a command");
    expect(toolTitle(call({ toolKind: "execute", status: "failed" }))).toBe("Ran a command");
    expect(toolTitle(call({ title: "  " }))).toBe("Using a tool");
    expect(toolTitle(call({ toolKind: "fetch", status: "completed" }))).toBe("Fetched a page");
  });
});

describe("live step of an untitled call", () => {
  const item = (over: object) =>
    ({ id: "t", agentId: "a", seq: 1, ts: 0, kind: "tool_call", locations: [], diffs: [], output: "", ...call(over) }) as unknown as TimelineItem;
  it("says what runs, never Working…", () => {
    expect(liveStep([item({ toolKind: "execute" })])).toEqual({ lead: "Running a command", detail: null, mono: false });
    expect(liveStep([item({ toolKind: "execute", command: "sleep 9" })])).toEqual({ lead: "Running", detail: "sleep 9", mono: true });
    expect(liveStep([item({})])?.lead).toBe("Using a tool");
    expect(liveStep([item({ toolKind: "read" })])?.lead).toBe("Reading a file");
  });
});

describe("toolClock", () => {
  it("shows the time after 30s and a silence after 2m", () => {
    expect(toolClock(0, 0, 29_000, formatElapsed)).toEqual({ elapsed: null, quiet: null });
    expect(toolClock(0, 0, 134_000, formatElapsed)).toEqual({ elapsed: "2m 14s", quiet: "no output for 2m" });
    expect(toolClock(0, 100_000, 134_000, formatElapsed)).toEqual({ elapsed: "2m 14s", quiet: null });
  });
  it("dates the output from its last change", () => {
    expect(outputChangedAt("c1", 0, 1000)).toBe(1000);
    expect(outputChangedAt("c1", 0, 5000)).toBe(1000);
    expect(outputChangedAt("c1", 4, 9000)).toBe(9000);
    expect(outputChangedAt("c1", 4, 99_000)).toBe(9000);
  });
});
