import { describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api";
import { seedSettings } from "@/lib/mock-data";
import { useApp } from "./app";

describe("settings changed while a save is in flight", () => {
  it("keeps the backend's newer settings when the older save answers", async () => {
    const settings = seedSettings(true);
    let answer!: (s: typeof settings) => void;
    const spy = vi
      .spyOn(api, "updateSettings")
      .mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    useApp.setState({ settings });
    const save = useApp.getState().setSettings({ ...settings, responseStyle: "concise" });
    useApp.getState().applyEvent({ type: "settings_changed", settings: { ...settings, responseStyle: "detailed" } });
    answer({ ...settings, responseStyle: "concise" });
    await save;
    expect(useApp.getState().settings?.responseStyle).toBe("detailed");
    spy.mockRestore();
  });
});
