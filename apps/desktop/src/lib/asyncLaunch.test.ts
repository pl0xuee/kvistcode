import { describe, expect, it } from "vitest";
import { isBackgroundLaunch, runningCount, subagentRuns } from "./agents";
import type { TimelineItem } from "./types";

const user: TimelineItem = { id: "u", agentId: "a", seq: 0, ts: 0, kind: "user_message", text: "go" };
const launch = (output: string, subagent: Record<string, unknown> = {}): Extract<TimelineItem, { kind: "tool_call" }> => ({
  id: "t1",
  agentId: "a",
  seq: 1,
  ts: 1,
  kind: "tool_call",
  toolCallId: "toolu_1",
  title: "Agent",
  toolKind: "think",
  status: "completed",
  locations: [],
  diffs: [],
  output,
  command: null,
  subagent: { kind: "godot-engineer", description: "Finish vfx-pass card", ...subagent },
});

describe("a launch the result calls async", () => {
  it("is a background sub-agent even without the request flag", () => {
    const it = launch("Async agent launched successfully. (This tool result is internal metadata)");
    expect(isBackgroundLaunch(it)).toBe(true);
    const runs = subagentRuns([user, it], true);
    expect(runs).toHaveLength(1);
    expect(runs[0]).toMatchObject({ state: "running", background: true, kind: "godot-engineer" });
    expect(runningCount(runs)).toBe(1);
  });
  it("is not one when the result says something else, or the call only manages sub-agents", () => {
    expect(isBackgroundLaunch(launch("Done: found 3 callers."))).toBe(false);
    expect(isBackgroundLaunch(launch("Async agent launched", { control: true }))).toBe(false);
  });
});

describe("a finished report that mentions the background", () => {
  it("is not a launch when the report is long", () => {
    const report = `${"Implemented the change and ran the tests. ".repeat(40)}The dev server is running in the background.`;
    expect(isBackgroundLaunch(launch(report))).toBe(false);
  });
  it("still counts Antigravity's short launch stub", () => {
    const stub =
      'Created the following subagent:\n{"conversationId": "conv-1"}\nThe subagent will send you a message when it has completed its task.';
    expect(isBackgroundLaunch(launch(stub))).toBe(true);
  });
});
