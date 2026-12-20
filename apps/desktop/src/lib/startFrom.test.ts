import { describe, expect, it } from "vitest";
import { isBranchRef, START_DEFAULT, startChoices } from "./startFrom";

const points = { current: "feature/x", defaultBranch: "main", branches: ["feature/x", "main", "release/1.4"] };

describe("startChoices", () => {
  it("offers the current branch, the default branch and the other branches", () => {
    expect(startChoices(points, true, null).map((c) => c.value)).toEqual([null, START_DEFAULT, "main", "release/1.4"]);
    expect(startChoices(points, true, null)[1].label).toBe("Latest main");
  });
  it("offers only current and default for repeated or several agents", () => {
    expect(startChoices(points, false, null).map((c) => c.value)).toEqual([null, START_DEFAULT]);
  });
  it("keeps a saved branch that isn't offered", () => {
    expect(startChoices(points, false, "gone").map((c) => c.value)).toEqual([null, START_DEFAULT, "gone"]);
  });
  it("names a detached HEAD and skips a missing default branch", () => {
    const c = startChoices({ current: null, defaultBranch: null, branches: [] }, true, null);
    expect(c).toHaveLength(1);
    expect(c[0].label).toBe("Current commit");
  });
});

describe("isBranchRef", () => {
  it("tells branch names from the current and default choices", () => {
    expect(isBranchRef("main")).toBe(true);
    expect(isBranchRef(START_DEFAULT)).toBe(false);
    expect(isBranchRef(null)).toBe(false);
  });
});
