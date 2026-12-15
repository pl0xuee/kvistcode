import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent } from "./types";

const deleteAgent = vi.fn();
const pushToast = vi.fn();
const toastError = vi.fn();
const confirmAction = vi.fn();
const archive = vi.fn();
vi.mock("./controller", () => ({
  activeBackend: () => ({ kind: "http" }),
  deleteAgent: (...a: unknown[]) => deleteAgent(...a),
  handleAuthError: () => false,
  pushToast: (...a: unknown[]) => pushToast(...a),
  toastError: (...a: unknown[]) => toastError(...a),
}));
vi.mock("./confirm", () => ({ confirmAction: (...a: unknown[]) => confirmAction(...a) }));
vi.mock("./api", async (orig) => ({
  ...(await orig<typeof import("./api")>()),
  api: { archive: (...a: unknown[]) => archive(...a) },
}));

const { confirmDeleteAgent, runProjectAction } = await import("./removeAgents");
const { getState, setState, initialState } = await import("./store");

const agent = (id: string, extra: Partial<Agent> = {}) => ({ id, title: id.toUpperCase(), status: "idle", archived: false, ...extra }) as Agent;
const UNSAVED = "Unsaved work: 1 uncommitted change in the worktree. Delete anyway to discard them.";

beforeEach(() => {
  for (const f of [deleteAgent, pushToast, toastError, confirmAction, archive]) f.mockReset();
  setState({ ...initialState });
});

describe("deleting one agent", () => {
  it("asks first and does nothing when cancelled", async () => {
    confirmAction.mockResolvedValue(false);
    expect(await confirmDeleteAgent(agent("a"))).toBe(false);
    expect(deleteAgent).not.toHaveBeenCalled();
  });

  it("asks again before discarding unsaved work, then deletes anyway", async () => {
    confirmAction.mockResolvedValue(true);
    deleteAgent.mockResolvedValueOnce({ outcome: "unsaved", message: UNSAVED }).mockResolvedValueOnce({ outcome: "deleted" });
    expect(await confirmDeleteAgent(agent("a", { worktree: true }))).toBe(true);
    expect(confirmAction).toHaveBeenCalledTimes(2);
    expect(confirmAction.mock.calls[0][0].body).toContain("Its worktree goes too");
    expect(confirmAction.mock.calls[1][0]).toMatchObject({
      title: "“A” has unsaved work",
      body: "1 uncommitted change in the worktree. Delete anyway to discard them.",
      confirmLabel: "Delete anyway",
    });
    expect(deleteAgent.mock.calls).toEqual([["a"], ["a", true]]);
  });

  it("keeps the agent when the second question is declined", async () => {
    confirmAction.mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    deleteAgent.mockResolvedValue({ outcome: "unsaved", message: UNSAVED });
    expect(await confirmDeleteAgent(agent("a", { worktree: true }))).toBe(false);
    expect(deleteAgent).toHaveBeenCalledTimes(1);
  });
});

describe("a project's agents", () => {
  it("deletes the idle ones and reports those kept for unsaved work", async () => {
    confirmAction.mockResolvedValue(true);
    deleteAgent.mockImplementation(async (id: string) =>
      id === "b" ? { outcome: "unsaved", message: UNSAVED } : { outcome: "deleted" },
    );
    await runProjectAction("delete", "test", [agent("a"), agent("b"), agent("c", { status: "working" })]);
    expect(confirmAction.mock.calls[0][0].title).toBe("Delete 2 agents in test?");
    expect(deleteAgent.mock.calls).toEqual([
      ["a", false, true],
      ["b", false, true],
    ]);
    const toast = pushToast.mock.calls[0][0];
    expect(toast.title).toBe("Deleted 1 agent. Kept 1 with unsaved work: “B”.");
    expect(toast.action.label).toBe("Delete anyway");
    // "Delete anyway" asks, then forces the ones kept.
    deleteAgent.mockResolvedValue({ outcome: "deleted" });
    toast.action.run();
    await vi.waitFor(() => expect(deleteAgent).toHaveBeenLastCalledWith("b", true));
  });

  it("archives the ones not archived yet", async () => {
    confirmAction.mockResolvedValue(true);
    archive.mockResolvedValue(undefined);
    setState({ agents: { a: agent("a"), b: agent("b", { archived: true }) } });
    await runProjectAction("archive", "test", [agent("a"), agent("b", { archived: true })]);
    expect(archive).toHaveBeenCalledTimes(1);
    expect(archive.mock.calls[0][1]).toBe("a");
    expect(getState().agents.a.archived).toBe(true);
    expect(pushToast.mock.calls[0][0].title).toBe("Archived 1 agent.");
  });

  it("doesn't ask when only working agents are left", async () => {
    await runProjectAction("delete", "test", [agent("a", { status: "working" })]);
    expect(confirmAction).not.toHaveBeenCalled();
    expect(pushToast.mock.calls[0][0].title).toBe("Nothing to do");
  });

  it("says so when every delete failed", async () => {
    confirmAction.mockResolvedValue(true);
    deleteAgent.mockResolvedValue({ outcome: "failed", error: new Error("boom") });
    await runProjectAction("delete", "test", [agent("a")]);
    expect(toastError).toHaveBeenCalledWith("Couldn't delete the agents", expect.any(Error));
    expect(pushToast).not.toHaveBeenCalled();
  });
});

describe("a project's agents that start working while asked", () => {
  it("leaves them alone", async () => {
    setState({ agents: { a: agent("a"), b: agent("b") } as never });
    confirmAction.mockImplementation(async () => {
      setState((s) => ({ agents: { ...s.agents, b: { ...s.agents.b, status: "working" } } }));
      return true;
    });
    deleteAgent.mockResolvedValue({ outcome: "deleted" });
    await runProjectAction("delete", "test", [agent("a"), agent("b")]);
    expect(deleteAgent.mock.calls).toEqual([["a", false, true]]);
  });
});
