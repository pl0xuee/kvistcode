import { describe, expect, it } from "vitest";
import { runningCount, subagentRuns } from "./subagents";
import type { TimelineItem } from "./types";

const MIN = 60_000;
const T0 = 1_000_000_000;
let n = 0;
const call = (id: string, ts: number, extra: Record<string, unknown> = {}): TimelineItem =>
  ({ id, agentId: "a", seq: ++n, ts, kind: "tool_call", toolCallId: id, title: id, toolKind: "other", status: "completed", locations: [], diffs: [], output: "", command: null, ...extra }) as unknown as TimelineItem;
const user = (ts: number): TimelineItem => ({ id: `u${ts}`, agentId: "a", seq: ++n, ts, kind: "user_message", text: "go" }) as unknown as TimelineItem;
const launch = (id: string, kind: string, ts: number) =>
  call(id, ts, { subagent: { kind, description: id, background: true }, output: `Async agent launched successfully.\nagentId: ${id}1` });
const at = (ms: number) => ({ now: T0 + ms, live: true });

describe("a fork that finished with a plain message", () => {
  // A reviewer in the same chat hands back; the fork just goes quiet when it is done.
  const work = [
    launch("fork", "fork", T0),
    launch("review", "general-purpose", T0),
    call("c1", T0 + MIN, { parentToolCallId: "fork" }),
    call("hb", T0 + MIN, { title: "SubagentHandback", parentToolCallId: "review" }),
  ];

  it("stops counting once it is quiet, in the turn that launched it and after a new message", () => {
    const sameTurn = [user(T0 - 1), ...work];
    const nextTurn = [user(T0 - 1), ...work, user(T0 + 2 * MIN)];
    for (const items of [sameTurn, nextTurn]) {
      expect(runningCount(subagentRuns(items, true, at(2 * MIN)))).toBe(1);
      expect(runningCount(subagentRuns(items, true, at(5 * MIN)))).toBe(0);
    }
  });

  it("keeps counting while one of its calls is open, or after it is resumed", () => {
    const open = [user(T0 - 1), ...work, call("c2", T0 + 2 * MIN, { parentToolCallId: "fork", status: "in_progress" })];
    expect(runningCount(subagentRuns(open, true, at(12 * MIN)))).toBe(1);
    const resumed = [user(T0 - 1), ...work, call("m", T0 + 10 * MIN, { title: "SendMessage", output: '{"resumedAgentId":"fork1"}' })];
    expect(runningCount(subagentRuns(resumed, true, at(11 * MIN)))).toBe(1);
  });

  it("leaves other sub-agents alone: a quiet one that has not reported is still running", () => {
    const items = [user(T0 - 1), ...work, launch("slow", "general-purpose", T0 + MIN), user(T0 + 2 * MIN)];
    expect(runningCount(subagentRuns(items, true, at(10 * MIN)))).toBe(1);
  });
});
