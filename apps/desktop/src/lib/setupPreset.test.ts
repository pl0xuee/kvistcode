import { describe, expect, it } from "vitest";
import { setupPreset } from "./modelSetup";
import type { Settings } from "./types";

type S = Pick<Settings, "autoCompactWindow" | "responseStyle" | "tokenSaver">;
const recommended: S = {
  autoCompactWindow: 250_000,
  responseStyle: "concise",
  tokenSaver: { outputFilter: false, bashOutputMaxChars: null, subagentModel: "sonnet" },
};
const saving: S = {
  ...recommended,
  tokenSaver: { ...recommended.tokenSaver, outputFilter: true, bashOutputMaxChars: 12_000 },
};
const with_ = (s: S, patch: Partial<S>): S => ({ ...s, ...patch });

describe("setupPreset", () => {
  it("recommended: everyday work, sub-agents on a smaller model, no output tidying", () => {
    expect(setupPreset(recommended, "everyday")).toBe("recommended");
    expect(
      setupPreset(
        with_(recommended, { tokenSaver: { ...recommended.tokenSaver, subagentModel: "haiku" } }),
        "everyday",
      ),
    ).toBe("recommended");
  });
  it("save tokens: recommended plus tidied output and an output cap, whatever the model pick", () => {
    expect(setupPreset(saving, "everyday")).toBe("save");
    expect(setupPreset(saving, null)).toBe("save");
  });
  it("custom when any field differs", () => {
    expect(setupPreset(recommended, null)).toBe("custom");
    expect(setupPreset(recommended, "routine")).toBe("custom");
    expect(setupPreset(with_(saving, { responseStyle: "detailed" }), "everyday")).toBe("custom");
    expect(setupPreset(with_(saving, { autoCompactWindow: null }), "everyday")).toBe("custom");
    expect(setupPreset(with_(saving, { tokenSaver: { ...saving.tokenSaver, subagentModel: null } }), "everyday")).toBe(
      "custom",
    );
    expect(
      setupPreset(with_(recommended, { tokenSaver: { ...recommended.tokenSaver, outputFilter: true } }), "everyday"),
    ).toBe("custom");
  });
});
