import { describe, expect, it } from "vitest";
import { bindingFor, capsFor, GO_TO, matchesShortcut, SHORTCUTS, shortcutConflict } from "./shortcuts";

const ctrlShift = (key: string, code: string) =>
  ({ key, code, ctrlKey: true, shiftKey: true, metaKey: false, altKey: false }) as KeyboardEvent;

describe("Go to … shortcuts", () => {
  const ids = SHORTCUTS.filter((s) => s.id.startsWith("go")).map((s) => s.id);

  it("has one for every screen, unbound until you pick keys", () => {
    expect(ids.sort()).toEqual(Object.keys(GO_TO).sort());
    for (const id of ids) {
      expect(bindingFor(id, {})).toBe("");
      expect(capsFor(id, {})).toEqual([]);
    }
  });

  it("fires once bound, and can't take keys another shortcut has", () => {
    expect(shortcutConflict("goUsage", "CmdOrCtrl+Shift+U", {})).toBeNull();
    const map = { goUsage: "CmdOrCtrl+Shift+U" };
    expect(matchesShortcut(ctrlShift("U", "KeyU"), "goUsage", map)).toBe(true);
    expect(matchesShortcut(ctrlShift("U", "KeyU"), "goAccounts", map)).toBe(false);
    expect(shortcutConflict("goAccounts", "CmdOrCtrl+Shift+U", map)).toMatch(/Go to Usage/);
  });
});
