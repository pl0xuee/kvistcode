import { describe, expect, it } from "vitest";
import { configFor } from "@/lib/mock-data";
import type { ConfigOption } from "@/lib/types";
import { effortInRow, effortSuffix, modelMenuWidth, pairModelEffort } from "./ConfigSelect";

const opt = (id: string, category: string | null, current: string, names: string[]): ConfigOption => ({
  id,
  name: id,
  category,
  currentValue: current,
  options: names.map((n) => ({ value: n.toLowerCase(), name: n, description: null })),
});

describe("model and effort share one chip", () => {
  it("takes Codex's reasoning out of the row and hands it to the model", () => {
    const options = configFor("codex");
    const p = pairModelEffort(options);
    expect(p.modelId).toBe("model");
    expect(p.effort?.id).toBe("effort");
    expect(p.options.map((o) => o.id)).toEqual(["model", "approval"]);
  });

  it("does the same for Claude's effort, and leaves Fast mode a switch of its own", () => {
    const p = pairModelEffort(configFor("claude"));
    expect(p.effort?.id).toBe("effort");
    expect(p.options.map((o) => o.id)).toEqual(["model", "mode", "fast", "agent"]);
  });

  it("leaves providers without effort alone (Grok, local models, Gemini, Claude on Haiku)", () => {
    for (const options of [
      configFor("grok"),
      configFor("local"),
      configFor("gemini"),
      configFor("claude", "haiku"),
      configFor("custom"),
    ]) {
      const p = pairModelEffort(options);
      expect(p.effort).toBeNull();
      expect(p.modelId).toBeNull();
      expect(p.options).toBe(options);
    }
  });

  it("keeps an effort with no model to ride on as its own picker", () => {
    const options = [opt("effort", "thought_level", "low", ["Low", "High"])];
    expect(pairModelEffort(options)).toEqual({ options, modelId: null, effort: null });
  });

  it("never pairs an on/off thinking switch, or the permission mode", () => {
    const options = [
      opt("mode", "mode", "default", ["Default", "Plan"]),
      opt("model", "model", "a", ["A", "B"]),
      opt("thinking", "other", "on", ["On", "Off"]),
    ];
    expect(pairModelEffort(options).effort).toBeNull();
  });

  it("names the effort after the model unless it is only the default", () => {
    expect(effortSuffix(opt("effort", "thought_level", "medium", ["Low", "Medium"]))).toBe("Medium");
    expect(effortSuffix(opt("effort", "thought_level", "default", ["Default", "High"]))).toBeNull();
    expect(effortSuffix(opt("effort", "thought_level", "auto", ["Auto", "High"]))).toBeNull();
    // A value the runtime no longer lists still shows.
    expect(effortSuffix(opt("effort", "thought_level", "turbo", ["Low"]))).toBe("turbo");
  });

  it("lays a few short levels out in a row, and long or many levels in a list", () => {
    expect(effortInRow(configFor("codex")[1])).toBe(true);
    expect(effortInRow(configFor("claude")[1])).toBe(true);
    expect(effortInRow(opt("effort", null, "a", ["Minimal", "Low", "Medium", "High", "Extra high", "Max"]))).toBe(
      false,
    );
    expect(effortInRow(opt("effort", null, "a", ["Think a little", "Think a lot", "Think very hard"]))).toBe(false);
  });

  it("widens the menu to keep six short levels in one row instead of a tall list", () => {
    const six = opt("effort", null, "medium", ["Default", "Low", "Medium", "High", "Xhigh", "Max"]);
    expect(effortInRow(six)).toBe(false);
    expect(effortInRow(six, true)).toBe(true);
    expect(modelMenuWidth(six)).toBe("w-80");
    expect(modelMenuWidth(configFor("claude")[1])).toBe("w-72");
    expect(modelMenuWidth(opt("effort", null, "a", ["Think a little", "Think a lot", "Think very hard"]))).toBe("w-72");
    expect(modelMenuWidth(null)).toBe("w-64");
  });
});
