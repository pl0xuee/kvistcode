import { describe, expect, it } from "vitest";
import { blankTrigger, eventFilterMode, parseEventFilter } from "./triggers";

describe("event filter", () => {
  it("reads null as the sender's defaults and [] as every event", () => {
    expect(eventFilterMode(null)).toBe("defaults");
    expect(eventFilterMode(undefined)).toBe("defaults");
    // Triggers saved before filters existed load as [] and keep firing on everything.
    expect(eventFilterMode([])).toBe("all");
    expect(eventFilterMode(["Issue.create"])).toBe("custom");
  });

  it("new triggers ask for the sender's defaults explicitly", () => {
    const t = blankTrigger([], undefined);
    expect("eventFilter" in t).toBe(true);
    expect(t.eventFilter).toBeNull();
  });

  it("splits a typed list on commas and spaces", () => {
    expect(parseEventFilter(" Issue.create,Comment  issue.created, Comment ,")).toEqual([
      "Issue.create",
      "Comment",
      "issue.created",
    ]);
    expect(parseEventFilter(" , ")).toEqual([]);
  });
});
