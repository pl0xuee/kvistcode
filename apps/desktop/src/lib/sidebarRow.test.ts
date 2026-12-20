import { describe, expect, it } from "vitest";
import { providersOnSeveralAccounts } from "./agents";
import { backgroundOf, backgroundRow, NO_BACKGROUND } from "./background";
import type { Agent } from "./types";

describe("backgroundRow", () => {
  it("counts everything still running after the turn", () => {
    expect(backgroundRow(backgroundOf(0, 0, 0, 0, { commands: 1, helpers: 1, monitors: 0 }))).toBe(
      "Working · 2 in background",
    );
    expect(backgroundRow(backgroundOf(1, 3, 5, 0))).toBe("Working · 1 in background");
    expect(backgroundRow(backgroundOf(0, 0, 0, 4))).toBe("Working · 4 in background");
  });

  it("says nothing with nothing running", () => {
    expect(backgroundRow(NO_BACKGROUND)).toBe("");
  });
});

describe("providersOnSeveralAccounts", () => {
  const ag = (provider: string, accountId: string, archived = false) =>
    ({ provider, accountId, archived }) as Pick<Agent, "provider" | "accountId" | "archived">;

  it("names providers whose agents use more than one account", () => {
    const agents = [ag("claude", "c1"), ag("claude", "c2"), ag("codex", "x1"), ag("codex", "x1")];
    expect([...providersOnSeveralAccounts(agents)]).toEqual(["claude"]);
  });

  it("leaves archived agents out", () => {
    expect(providersOnSeveralAccounts([ag("claude", "c1"), ag("claude", "c2", true)]).size).toBe(0);
  });
});
