import { beforeEach, describe, expect, it, vi } from "vitest";
import { seedAccounts, seedAgents, seedProviders, seedSettings } from "@/lib/mock-data";
import type { Agent, AppState } from "@/lib/types";

// Fresh store (and its suppressed set) for every test.
async function fresh() {
  vi.resetModules();
  const { api } = await import("@/lib/api");
  const app = await import("./app");
  const snapshots: AppState[] = [];
  vi.spyOn(api, "getState").mockImplementation(() => Promise.resolve(snapshots.shift()!));
  const listItems = vi.spyOn(api, "listItems").mockResolvedValue([]);
  const snapshot = (agents: Agent[]): AppState => ({
    agents,
    accounts: seedAccounts().filter((a) => a.provider !== "custom"),
    providers: seedProviders(),
    settings: seedSettings(true),
    settingsRevision: 1,
    version: "1.0.0",
    platform: "linux",
  });
  return { ...app, snapshots, snapshot, listItems };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("an agent whose delete can still be undone", () => {
  it("stays hidden when the state is loaded again meanwhile", async () => {
    const { useApp, suppressAgent, snapshots, snapshot, listItems } = await fresh();
    const agents = seedAgents().slice(0, 3);
    snapshots.push(snapshot(agents));
    await useApp.getState().boot();
    const gone = { ...agents[0], pendingPermissions: 1 };

    // Deleted with Undo: hidden at once, deleted for real a few seconds later.
    suppressAgent(gone.id, true);
    const rest = { ...useApp.getState().agents };
    delete rest[gone.id];
    useApp.setState({ agents: rest });

    // The event stream reconnects meanwhile: the server still lists the agent.
    listItems.mockClear();
    snapshots.push(snapshot([gone, ...agents.slice(1)]));
    await useApp.getState().boot();
    expect(useApp.getState().agents[gone.id]).toBeUndefined();
    expect(Object.keys(useApp.getState().agents)).toHaveLength(2);
    // Nor is its timeline loaded for Needs you.
    expect(listItems).not.toHaveBeenCalledWith(gone.id, expect.anything());

    // A late reply about it doesn't bring it back either.
    useApp.getState().upsertAgent({ ...gone, updatedAt: gone.updatedAt + 1 });
    expect(useApp.getState().agents[gone.id]).toBeUndefined();

    // Undo: it shows again, and the next load keeps it.
    suppressAgent(gone.id, false);
    snapshots.push(snapshot(agents));
    await useApp.getState().boot();
    expect(useApp.getState().agents[gone.id]).toBeDefined();
  });
});
