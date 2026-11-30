import { describe, expect, it } from "vitest";
import { CODE_COLLAPSE_LINES, codeCollapses, codeWasShown, markCodeShown, messageRole } from "./collapse";

describe("codeCollapses", () => {
  it("folds long code unless it was watched streaming", () => {
    expect(codeCollapses(CODE_COLLAPSE_LINES, false)).toBe(false);
    expect(codeCollapses(CODE_COLLAPSE_LINES + 1, false)).toBe(true);
    expect(codeCollapses(200, true)).toBe(false);
  });
});

describe("messageRole", () => {
  const m = { final: true, latest: true, trailingActivity: false, turnOpen: false };
  it("types the closing message of the latest turn as the answer", () => {
    expect(messageRole(m)).toBe("latest");
    expect(messageRole({ ...m, latest: false })).toBe("answer");
  });
  it("types everything before it as narration", () => {
    expect(messageRole({ ...m, final: false })).toBe("narration");
  });
  it("keeps the newest message the answer while it streams, and demotes it once the agent moves on", () => {
    expect(messageRole({ ...m, turnOpen: true })).toBe("latest");
    expect(messageRole({ ...m, turnOpen: true, trailingActivity: true })).toBe("narration");
  });
  it("promotes it again when the turn ends on a tool call (there is no better answer)", () => {
    expect(messageRole({ ...m, turnOpen: false, trailingActivity: true })).toBe("latest");
  });
});

describe("code blocks shown in full", () => {
  it("are remembered past the component (a virtualized row remounts)", () => {
    const code = "x\n".repeat(CODE_COLLAPSE_LINES + 5);
    expect(codeWasShown(code)).toBe(false);
    markCodeShown(code, true);
    expect(codeWasShown(code)).toBe(true);
    expect(codeCollapses(CODE_COLLAPSE_LINES + 5, codeWasShown(code))).toBe(false);
    markCodeShown(code, false);
    expect(codeWasShown(code)).toBe(false);
  });

  it("forget the oldest once there are many", () => {
    const first = "first block";
    markCodeShown(first, true);
    for (let i = 0; i < 600; i++) markCodeShown(`block ${i}`, true);
    expect(codeWasShown(first)).toBe(false);
    expect(codeWasShown("block 599")).toBe(true);
  });
});
