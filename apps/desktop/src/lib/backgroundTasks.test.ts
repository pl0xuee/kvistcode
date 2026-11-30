import { describe, expect, it } from "vitest";
import {
  backgroundActive,
  backgroundDetail,
  backgroundNote,
  backgroundOf,
  backgroundPill,
  backgroundShort,
  NO_BACKGROUND,
  recentTaskLaunches,
  taskLaunchKind,
  TASK_MAX_AGE_MS,
  tasksPhrase,
} from "./background";
import type { TimelineItem } from "./types";

const tasks = (commands: number, helpers: number, monitors = 0) =>
  backgroundOf(0, 0, 0, 0, { commands, helpers, monitors });

describe("background tasks: wording", () => {
  it("names commands, helpers and monitors running in the background", () => {
    expect(backgroundShort(tasks(1, 0))).toBe("1 command running in the background");
    expect(backgroundShort(tasks(0, 2))).toBe("2 helpers running in the background");
    expect(backgroundShort(tasks(1, 1))).toBe("1 command and 1 helper running in the background");
    expect(tasksPhrase(tasks(2, 1, 1))).toBe("2 commands, 1 helper and 1 monitor");
    expect(backgroundPill(tasks(1, 0))).toBe("Turn finished · 1 command running");
    expect(backgroundDetail(tasks(1, 0))).toBe("Its turn finished. 1 command is still running.");
    expect(backgroundDetail(tasks(1, 2))).toBe("Its turn finished. 1 command and 2 helpers are still running.");
    expect(backgroundNote(tasks(1, 0))).toBe("1 command is still running");
    expect(backgroundNote(tasks(0, 2))).toBe("2 helpers are still running");
  });

  it("counts as background work, after any workflow", () => {
    expect(backgroundActive(tasks(1, 0))).toBe(true);
    expect(backgroundActive(tasks(0, 0))).toBe(false);
    expect(tasks(0, 0)).toBe(NO_BACKGROUND);
    expect(tasks(1, 1)).toBe(tasks(1, 1));
    const both = backgroundOf(1, 2, 5, 0, { commands: 1, helpers: 0, monitors: 0 });
    expect(backgroundShort(both)).toBe("Workflow 2 of 5 running");
    expect(backgroundDetail(both)).toBe(
      "Its turn finished. A workflow is still running: 2 of 5 agents working. 1 command is still running.",
    );
    expect(backgroundNote(both)).toBe("A workflow is still running");
  });
});

let seq = 0;
const call = (output: string, over: Record<string, unknown> = {}): TimelineItem =>
  ({
    id: `i${++seq}`,
    agentId: "a",
    seq,
    ts: 1_000_000,
    kind: "tool_call",
    toolCallId: `t${seq}`,
    title: "x",
    toolKind: "execute",
    status: "completed",
    locations: [],
    diffs: [],
    output,
    command: null,
    ...over,
  }) as TimelineItem;

// Tool results as Claude Code writes them (scrubbed from real sessions).
const TASKS = "/tmp/claude-1000/-work-proj/6a5ad1cf/tasks";
const COMMAND = `\`\`\`console\nCommand running in background with ID: b5b9oy4va. Output is being written to: ${TASKS}/b5b9oy4va.output. You will be notified when it completes.\n\`\`\``;
const HELPER = `Async agent launched successfully.\nagentId: a59e48618094277f5 (internal ID - do not mention to user.)\nThe agent is working in the background.\noutput_file: ${TASKS}/a59e48618094277f5.output`;
const MONITOR =
  "Monitor started (task b5rwv8gc2, expires in 30m unless the source ends first). You will be notified on each event.";

describe("background tasks: launches", () => {
  it("recognises the launch results", () => {
    expect(taskLaunchKind(call(COMMAND))).toBe("command");
    expect(taskLaunchKind(call(HELPER, { subagent: { kind: "general-purpose", background: true } }))).toBe("helper");
    expect(taskLaunchKind(call(MONITOR))).toBe("monitor");
  });

  it("ignores lookalikes, failed calls and a helper's own calls", () => {
    expect(taskLaunchKind(call("agentId: string;\noutput_file: /x/tasks/y.output"))).toBeNull();
    expect(taskLaunchKind(call("Async agent launched successfully."))).toBeNull();
    expect(taskLaunchKind(call(COMMAND, { status: "failed" }))).toBeNull();
    expect(taskLaunchKind(call(COMMAND, { parentToolCallId: "t0" }))).toBeNull();
  });

  it("keeps the last 12 hours, newest first", () => {
    const now = 100 * 3600_000;
    const items = [
      call(COMMAND, { ts: now - TASK_MAX_AGE_MS - 1 }),
      call(HELPER, { ts: now - 5_000 }),
      call("plain", { ts: now - 4_000 }),
      call(COMMAND, { ts: now - 1_000 }),
    ];
    expect(recentTaskLaunches(items, now).map((l) => [l.toolCallId, l.kind])).toEqual([
      [items[3].kind === "tool_call" ? items[3].toolCallId : "", "command"],
      [items[1].kind === "tool_call" ? items[1].toolCallId : "", "helper"],
    ]);
    expect(recentTaskLaunches([], now)).toEqual([]);
  });
});
