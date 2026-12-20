import { describe, expect, it } from "vitest";
import { NEEDS_FULL, PAIR_FULL_COMMAND } from "./transport";

describe("NEEDS_FULL", () => {
  it("is plain text that ends in the command, so a tooltip can show it as code", () => {
    expect(NEEDS_FULL).not.toMatch(/`/);
    expect(NEEDS_FULL.endsWith(PAIR_FULL_COMMAND)).toBe(true);
    expect(PAIR_FULL_COMMAND).toBe("kvistcode-server --pair --full");
  });
});
