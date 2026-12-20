// The cheat sheet writes Shift the way the shortcut settings do: "Shift" beside "Ctrl" and "Alt", "⇧" on a Mac.
import { describe, expect, it } from "vitest";
import { capLabel } from "./ShortcutHelp";

describe("the shortcut cheat sheet", () => {
  it("spells out Shift outside macOS", () => {
    expect(capLabel("⇧", false)).toBe("Shift");
    expect(capLabel("⇧", true)).toBe("⇧");
    expect(capLabel("A", false)).toBe("A");
    expect(capLabel("⏎", false)).toBe("⏎");
  });
});
