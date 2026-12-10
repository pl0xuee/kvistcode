import { beforeEach, describe, expect, it, vi } from "vitest";
import { seedAccounts, seedAgents, seedProviders, seedSettings } from "@/lib/mock-data";
import type { Account, Agent, AppState, Settings } from "@/lib/types";

// Fresh store (and its revision bookkeeping) for every test.
async function fresh() {
  vi.resetModules();
  const { api } = await import("@/lib/api");
  const app = await import("./app");
  const snapshots: AppState[] = [];
  vi.spyOn(api, "getState").mockImplementation(() => Promise.resolve(snapshots.shift()!));
  const save = vi.spyOn(api, "updateSettings");
  const settings = seedSettings(true);
  const snapshot = (agents: Agent[], accounts: Account[], s: Settings, settingsRevision: number): AppState => ({
    agents,
    accounts,
    providers: seedProviders(),
    settings: s,
    settingsRevision,
    version: "1.0.0",
    platform: "linux",
  });
  return {
    useApp: app.useApp,
    isRemoved: app.isRemoved,
    onAgentRemoved: app.onAgentRemoved,
    snapshots,
    snapshot,
    save,
    settings,
  };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("boot again after the event stream dropped (resync)", () => {
  it("drops agents and accounts deleted on the server meanwhile", async () => {
    const { useApp, isRemoved, onAgentRemoved, snapshots, snapshot, settings } = await fresh();
    const agents = seedAgents().slice(0, 3);
    const accounts = seedAccounts()
      .filter((a) => a.provider !== "custom")
      .slice(0, 2);
    snapshots.push(snapshot(agents, accounts, settings, 1));
    await useApp.getState().boot();
    expect(Object.keys(useApp.getState().agents).sort()).toEqual(agents.map((a) => a.id).sort());
    useApp.setState({ items: { [agents[0].id]: [] } });

    // While the stream was down, the phone deleted an agent and an account.
    const pruned: string[] = [];
    onAgentRemoved((id) => pruned.push(id));
    snapshots.push(snapshot(agents.slice(1), accounts.slice(1), settings, 1));
    await useApp.getState().boot();
    expect(useApp.getState().agents[agents[0].id]).toBeUndefined();
    expect(useApp.getState().items[agents[0].id]).toBeUndefined();
    expect(Object.keys(useApp.getState().agents)).toHaveLength(2);
    expect(useApp.getState().accounts.map((a) => a.id)).toEqual([accounts[1].id]);
    // Pruned like a real agent_removed: a late event or reply can't bring it back.
    expect(pruned).toEqual([agents[0].id]);
    expect(isRemoved(agents[0].id)).toBe(true);
    useApp.getState().applyEvent({ type: "agent_updated", agent: agents[0] });
    expect(useApp.getState().agents[agents[0].id]).toBeUndefined();
  });

  it("keeps an agent created while the snapshot was on its way", async () => {
    const { useApp, snapshots, snapshot, settings } = await fresh();
    const [a, b] = seedAgents();
    snapshots.push(snapshot([a], [], settings, 1));
    const booting = useApp.getState().boot();
    useApp.getState().applyEvent({ type: "agent_updated", agent: b });
    await booting;
    expect(Object.keys(useApp.getState().agents).sort()).toEqual([a.id, b.id].sort());
  });
});

describe("settings after the server restarted (its revisions start over)", () => {
  it("takes the new run's settings and bases the next save on them", async () => {
    const { useApp, snapshots, snapshot, save, settings } = await fresh();
    snapshots.push(snapshot([], [], settings, 12));
    await useApp.getState().boot();

    // Restarted, then changed from the phone: revision 2 of the new run.
    const fromPhone = { ...settings, responseStyle: "detailed" as const };
    snapshots.push(snapshot([], [], fromPhone, 2));
    await useApp.getState().boot();
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");

    // Later changes are heard, not dropped as older than revision 12.
    useApp
      .getState()
      .applyEvent({ type: "settings_changed", settings: { ...fromPhone, dailyBudgetUsd: 7 }, revision: 3 });
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(7);

    save.mockResolvedValue({ settings: { ...fromPhone, dailyBudgetUsd: 7, agentBudgetUsd: 1 }, revision: 4 });
    await useApp.getState().patchSettings({ agentBudgetUsd: 1 });
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ responseStyle: "detailed", dailyBudgetUsd: 7 }), 3);
  });

  it("still keeps a newer event over a snapshot from the same run", async () => {
    const { useApp, snapshots, snapshot, settings } = await fresh();
    snapshots.push(snapshot([], [], settings, 5));
    await useApp.getState().boot();
    // The snapshot (revision 6) was made before a change whose event (7) arrives first.
    snapshots.push(snapshot([], [], { ...settings, dailyBudgetUsd: 1 }, 6));
    const booting = useApp.getState().boot();
    useApp
      .getState()
      .applyEvent({ type: "settings_changed", settings: { ...settings, dailyBudgetUsd: 9 }, revision: 7 });
    await booting;
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(9);
    useApp.getState().applyEvent({ type: "settings_changed", settings, revision: 5 });
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(9);
  });
});
