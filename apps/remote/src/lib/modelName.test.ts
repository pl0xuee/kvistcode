import { describe, expect, it } from "vitest";
import { choiceName, modelName, unlistedModelHint } from "./config";

describe("model names", () => {
  it("names a model listed only by its ID", () => {
    expect(modelName("claude-opus-5-5", "claude-opus-5-5")).toBe("Opus 5.5");
    expect(modelName("claude-fable-5-2", "claude-fable-5-2")).toBe("Fable 5.2");
    expect(modelName("claude-sonnet-5-20261001", "claude-sonnet-5-20261001")).toBe("Sonnet 5");
    expect(modelName("Opus", "opus")).toBe("Opus");
    expect(modelName("gpt-5", "gpt-5")).toBe("gpt-5");
  });

  it("explains why only the ID is listed", () => {
    expect(unlistedModelHint("claude-opus-5-5", "claude-opus-5-5")).toMatch(/no longer offers/);
    expect(unlistedModelHint("Opus", "opus")).toBeNull();
    expect(unlistedModelHint("gpt-5", "gpt-5")).toBeNull();
  });

  it("uses the name on the chip", () => {
    const o = { id: "model", name: "Model", currentValue: "claude-opus-5-5", options: [{ value: "claude-opus-5-5", name: "claude-opus-5-5" }] };
    expect(choiceName(o as never)).toBe("Opus 5.5");
  });
});
