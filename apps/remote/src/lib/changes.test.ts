import { describe, expect, it } from "vitest";
import { hasChanges } from "./changes";
import type { TimelineItem } from "./types";

const base = { agentId: "a", seq: 1, ts: 0, id: "i" };
const summary = (files: string[]) => ({ ...base, kind: "turn_summary", durationMs: 1, files, toolCalls: 0, commands: 0, costUsd: 0, tokens: 0 }) as unknown as TimelineItem;
const tool = (toolKind: string, status = "completed", diffs: unknown[] = []) =>
  ({ ...base, kind: "tool_call", toolCallId: "t", title: "", toolKind, status, locations: [], diffs, output: "", command: null }) as unknown as TimelineItem;

describe("hasChanges", () => {
  it("is true with a pull request, whatever is loaded", () => {
    expect(hasChanges(undefined, true)).toBe(true);
  });

  it("is true after a turn that changed files, or a finished edit", () => {
    expect(hasChanges([summary(["a.ts"])], false)).toBe(true);
    expect(hasChanges([tool("edit")], false)).toBe(true);
    expect(hasChanges([tool("execute", "completed", [{ path: "a.ts" }])], false)).toBe(true);
  });

  it("is false for reading, a failed edit, or a turn without files", () => {
    expect(hasChanges([tool("read"), tool("edit", "failed"), summary([])], false)).toBe(false);
    expect(hasChanges(undefined, false)).toBe(false);
  });
});
