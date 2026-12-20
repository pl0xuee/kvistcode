import { describe, expect, it } from "vitest";
import { isLimitNotice } from "./rows";

describe("isLimitNotice", () => {
  it("knows the providers' limit messages", () => {
    expect(isLimitNotice("Usage limit reached for Claude Max (Work). It resets at 3:00 PM.")).toBe(true);
    expect(isLimitNotice("Error: status 429 Too Many Requests")).toBe(true);
    expect(isLimitNotice("You exceeded your current quota")).toBe(true);
    expect(isLimitNotice("RESOURCE_EXHAUSTED")).toBe(true);
    expect(isLimitNotice("Your credit balance is too low")).toBe(true);
  });

  it("leaves other errors alone", () => {
    expect(isLimitNotice("The agent process exited unexpectedly.")).toBe(false);
    expect(isLimitNotice("Port 4290 is in use")).toBe(false);
  });
});
