import { describe, expect, it } from "vitest";
import type { AgentStatus } from "@/lib/types";
import { headerFold, headerSaysStatus, tileStatusWord } from "./headerFold";

describe("headerFold", () => {
  it("shows everything before the width is measured", () => {
    expect(headerFold(0)).toEqual({ noBudget: false, tight: false });
  });

  it("drops the budget chip below 600px and folds the buttons into ⋯ below 520px", () => {
    expect(headerFold(640)).toEqual({ noBudget: false, tight: false });
    expect(headerFold(599)).toEqual({ noBudget: true, tight: false });
    expect(headerFold(520)).toEqual({ noBudget: true, tight: false });
    expect(headerFold(519)).toEqual({ noBudget: true, tight: true });
    // A tile in a 2-up grid at 1440px is about 400px wide.
    expect(headerFold(395)).toEqual({ noBudget: true, tight: true });
  });
});

describe("tile status words", () => {
  const view = (dot: AgentStatus, over: { done?: boolean; limited?: boolean } = {}) => ({
    dot,
    done: false,
    limited: false,
    ...over,
  });

  it("names the states that want someone, and only those", () => {
    expect(tileStatusWord(view("needs_permission"))).toBe("Needs you");
    expect(tileStatusWord(view("error"))).toBe("Error");
    expect(tileStatusWord(view("interrupted"))).toBe("Interrupted");
    expect(tileStatusWord(view("working", { limited: true }))).toBe("Rate limited");
    expect(tileStatusWord(view("working"))).toBeNull();
    expect(tileStatusWord(view("idle", { done: true }))).toBeNull();
  });

  it("the header doesn't say the status a second time when rate limited", () => {
    expect(headerSaysStatus(view("working"))).toBe(true);
    expect(headerSaysStatus(view("working", { limited: true }))).toBe(false);
    expect(headerSaysStatus(view("idle"))).toBe(false);
    expect(headerSaysStatus(view("idle", { done: true }))).toBe(true);
  });
});
