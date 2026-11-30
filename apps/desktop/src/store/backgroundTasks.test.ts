import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { seedAgents } from "@/lib/mock-data";
import type { Agent, BackgroundTasks, TimelineItem } from "@/lib/types";

const tasksFor = vi.fn<(agentId: string) => Promise<BackgroundTasks>>();
vi.mock("@/lib/api", () => ({
  api: {
    workflowProgress: () => Promise.reject(new Error("no workflows here")),
    backgroundFinished: () => Promise.resolve(),
    backgroundTasks: (a: string) => tasksFor(a),
  },
}));

const { forgetAgentDerived } = await import("@/components/agent/derived");
const { NO_BACKGROUND } = await import("@/lib/background");
const { resetWorkflows } = await import("@/lib/workflows");
const { useApp } = await import("./app");
const { useUi } = await import("./ui");
const { installBackgroundTracker, statusView, useBackgroundStore, TASK_POLL_MS } = await import("./background");

const ID = "a-bgt";
const base: Agent = { ...seedAgents()[0], id: ID, status: "idle", unread: true, archived: false };
const TASKS = "/tmp/claude-1000/-work-proj/6a5ad1cf/tasks";
const COMMAND = `\`\`\`console\nCommand running in background with ID: b6hfbdzv3. Output is being written to: ${TASKS}/b6hfbdzv3.output. You will be notified when it completes.\n\`\`\``;
const HELPER = `Async agent launched successfully.\nagentId: a59e48618094277f5 (internal ID)\nThe agent is working in the background.\noutput_file: ${TASKS}/a59e48618094277f5.output`;

let seq = 0;
const item = (over: Record<string, unknown>): TimelineItem =>
  ({ id: `i${++seq}`, agentId: ID, seq, ts: Date.now(), ...over }) as TimelineItem;
const call = (toolCallId: string, output: string, over: Record<string, unknown> = {}) =>
  item({
    kind: "tool_call",
    toolCallId,
    title: "gh run watch 1 --exit-status",
    toolKind: "execute",
    status: "completed",
    locations: [],
    diffs: [],
    output,
    command: null,
    ...over,
  });
const helper = () =>
  call("h1", HELPER, {
    title: "Review the diff",
    toolKind: "think",
    subagent: { kind: "general-purpose", background: true },
  });
const timeline = () => [
  item({ kind: "user_message", text: "watch CI" }),
  call("c1", COMMAND),
  helper(),
  item({ kind: "agent_message", text: "Watching CI." }),
];

function setAgent(status: Agent["status"], items: TimelineItem[], over: Partial<Agent> = {}) {
  useApp.setState({ agents: { [ID]: { ...base, status, ...over } }, items: { [ID]: items } });
}
const bg = () => useBackgroundStore.getState().byAgent[ID] ?? NO_BACKGROUND;
const running = (commands: number, helpers: number): BackgroundTasks => ({ commands, helpers, monitors: 0 });

let off: (() => void) | null = null;

beforeEach(() => {
  vi.useFakeTimers();
  const root = { dataset: {} as Record<string, string> };
  vi.stubGlobal("document", {
    documentElement: root,
    hidden: false,
    hasFocus: () => true,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  });
  vi.stubGlobal("window", { addEventListener: vi.fn(), removeEventListener: vi.fn() });
  tasksFor.mockReset();
  resetWorkflows();
  forgetAgentDerived(ID);
  useApp.setState({ agents: {}, items: {} });
  useUi.setState({ view: "agents", selectedAgentId: null, windowFocused: true });
});

afterEach(() => {
  off?.();
  off = null;
  resetWorkflows();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("background tracker: commands and helpers", () => {
  it("turn ended + a command and a helper running => working in the background, until they end", async () => {
    tasksFor.mockResolvedValue(running(1, 1));
    setAgent("idle", timeline());
    off = installBackgroundTracker();
    await vi.advanceTimersByTimeAsync(1_000);

    expect(tasksFor).toHaveBeenCalledWith(ID);
    // The helper is counted once (the core's answer), not also as "may be running".
    expect(bg()).toMatchObject({ commands: 1, helpers: 1, subagents: 0 });
    const view = statusView(useApp.getState().agents[ID], false, bg());
    expect(view).toMatchObject({ done: false, background: true, dot: "working" });
    expect(view.meta.label).toBe("1 command and 1 helper running in the background");
    expect(view.pill).toBe("Turn finished · 1 command and 1 helper running");

    tasksFor.mockResolvedValue(running(1, 0));
    await vi.advanceTimersByTimeAsync(TASK_POLL_MS);
    expect(statusView(useApp.getState().agents[ID], false, bg()).meta.label).toBe(
      "1 command running in the background",
    );

    tasksFor.mockResolvedValue(running(0, 0));
    await vi.advanceTimersByTimeAsync(TASK_POLL_MS);
    expect(bg()).toBe(NO_BACKGROUND);
    expect(useBackgroundStore.getState().finishedAt[ID]).toBeGreaterThan(0);
    // Nothing left to poll.
    tasksFor.mockClear();
    await vi.advanceTimersByTimeAsync(TASK_POLL_MS * 3);
    expect(tasksFor).not.toHaveBeenCalled();
  });

  it("a working, stopped or archived agent has nothing behind its turn", async () => {
    tasksFor.mockResolvedValue(running(1, 0));
    setAgent("working", timeline());
    off = installBackgroundTracker();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(tasksFor).not.toHaveBeenCalled();
    expect(bg().commands ?? 0).toBe(0);

    setAgent("idle", timeline());
    await vi.advanceTimersByTimeAsync(1_000);
    expect(bg()).toMatchObject({ commands: 1 });

    setAgent("stopped", timeline());
    await vi.advanceTimersByTimeAsync(0);
    expect(bg()).toBe(NO_BACKGROUND);

    setAgent("idle", timeline(), { archived: true });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(bg()).toBe(NO_BACKGROUND);
  });

  it("an agent with no background launches is never asked about", async () => {
    setAgent("idle", [item({ kind: "user_message", text: "hi" }), call("c1", "ok")]);
    off = installBackgroundTracker();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(tasksFor).not.toHaveBeenCalled();
  });

  it("an idle agent whose timeline isn't loaded is asked too (the sidebar after a restart)", async () => {
    tasksFor.mockResolvedValue(running(1, 0));
    useApp.setState({
      agents: { [ID]: { ...base, status: "idle", running: true, lastActivityAt: Date.now() } },
      items: {},
    });
    off = installBackgroundTracker();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(tasksFor).toHaveBeenCalledWith(ID);
    expect(bg()).toMatchObject({ commands: 1 });

    tasksFor.mockResolvedValue(running(0, 0));
    await vi.advanceTimersByTimeAsync(TASK_POLL_MS);
    expect(bg()).toBe(NO_BACKGROUND);
  });

  it("a read that fails claims nothing", async () => {
    tasksFor.mockRejectedValue(new Error("gone"));
    setAgent("idle", [item({ kind: "user_message", text: "watch CI" }), call("c1", COMMAND)]);
    off = installBackgroundTracker();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(bg()).toBe(NO_BACKGROUND);
  });
});
