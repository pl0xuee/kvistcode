import { describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api";
import { seedSettings } from "@/lib/mock-data";
import type { SavedSettings } from "@/lib/types";
import { useApp } from "./app";

describe("settings changed while a save is in flight", () => {
  it("keeps the backend's newer settings when the older save answers", async () => {
    const settings = seedSettings(true);
    let answer!: (s: SavedSettings) => void;
    const spy = vi
      .spyOn(api, "updateSettings")
      .mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    useApp.setState({ settings });
    const save = useApp.getState().setSettings({ ...settings, responseStyle: "concise" });
    // The phone's write landed after the save: its revision is the newer one.
    useApp.getState().applyEvent({
      type: "settings_changed",
      settings: { ...settings, responseStyle: "detailed" },
      revision: 3,
    });
    answer({ settings: { ...settings, responseStyle: "concise" }, revision: 2 });
    await save;
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");
    spy.mockRestore();
  });
});
