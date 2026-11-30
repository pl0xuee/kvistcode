import { beforeEach, describe, expect, it, vi } from "vitest";
import { seedSettings } from "@/lib/mock-data";
import type { SavedSettings, Settings } from "@/lib/types";

// Fresh store (and its revision bookkeeping) for every test.
async function fresh() {
  vi.resetModules();
  const { api } = await import("@/lib/api");
  const { useApp } = await import("./app");
  const replies: ((s: SavedSettings) => void)[] = [];
  const failures: ((e: Error) => void)[] = [];
  const save = vi.spyOn(api, "updateSettings").mockImplementation(
    () =>
      new Promise((resolve, reject) => {
        replies.push(resolve);
        failures.push(reject);
      }),
  );
  const base = seedSettings(true);
  const heard = (settings: Settings, revision: number) =>
    useApp.getState().applyEvent({ type: "settings_changed", settings, revision });
  heard(base, 1);
  return { useApp, save, replies, failures, base, heard };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("settings saved while the backend changes them too", () => {
  it("shows the merged reply when the phone's event came first", async () => {
    const { useApp, save, replies, base, heard } = await fresh();
    const mine = { ...base, dailyBudgetUsd: 5 };
    const pending = useApp.getState().setSettings(mine);
    expect(save).toHaveBeenCalledWith(mine, 1);
    // The phone's change, saved before the window's: it doesn't have the window's edit.
    heard({ ...base, responseStyle: "detailed" }, 2);
    // The user's edit stays on screen while the save is in flight.
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
    // The backend merged both.
    replies[0]({ settings: { ...base, responseStyle: "detailed", dailyBudgetUsd: 5 }, revision: 3 });
    await pending;
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
    // A late copy of the older event changes nothing, and the next save is based on the reply.
    heard({ ...base, responseStyle: "detailed" }, 2);
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
    void useApp.getState().patchSettings({ agentBudgetUsd: 1 });
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ agentBudgetUsd: 1, dailyBudgetUsd: 5 }), 3);
  });

  it("shows the phone's newer event when the window's reply is older", async () => {
    const { useApp, replies, base, heard } = await fresh();
    const pending = useApp.getState().setSettings({ ...base, dailyBudgetUsd: 5 });
    heard({ ...base, responseStyle: "detailed", dailyBudgetUsd: 5 }, 3);
    expect(useApp.getState().settings?.responseStyle).toBe(base.responseStyle);
    replies[0]({ settings: { ...base, dailyBudgetUsd: 5 }, revision: 2 });
    await pending;
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
  });

  it("doesn't show an earlier save's reply over a later edit still in flight", async () => {
    const { useApp, save, replies, base } = await fresh();
    const first = useApp.getState().setSettings({ ...base, dailyBudgetUsd: 5 });
    const second = useApp.getState().patchSettings({ agentBudgetUsd: 1 });
    // Both were made from revision 1: the backend merges the second onto the first.
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ dailyBudgetUsd: 5, agentBudgetUsd: 1 }), 1);
    replies[0]({ settings: { ...base, dailyBudgetUsd: 5 }, revision: 2 });
    await first;
    expect(useApp.getState().settings?.agentBudgetUsd).toBe(1);
    replies[1]({ settings: { ...base, dailyBudgetUsd: 5, agentBudgetUsd: 1 }, revision: 3 });
    await second;
    expect(useApp.getState().settings?.agentBudgetUsd).toBe(1);
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
  });

  it("a failed save goes back to the newest backend copy", async () => {
    const { useApp, failures, base, heard } = await fresh();
    const pending = useApp.getState().setSettings({ ...base, dailyBudgetUsd: 5 });
    heard({ ...base, responseStyle: "detailed" }, 2);
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(5);
    failures[0](new Error("disk full"));
    await expect(pending).rejects.toThrow("disk full");
    expect(useApp.getState().settings?.dailyBudgetUsd).toBe(base.dailyBudgetUsd);
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");
  });
});
