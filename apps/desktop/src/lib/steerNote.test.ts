import { describe, expect, it } from "vitest";
import { canResend, steerNote } from "./sendNow";
import type { TimelineItem } from "./types";

const msg = (id: string, steer?: "pending" | "read" | "requeued" | "notDelivered" | "resent"): TimelineItem => ({
  id,
  agentId: "a",
  seq: 1,
  ts: 1,
  kind: "user_message",
  text: "hi",
  attachments: [],
  midTurn: true,
  steer,
});

describe("steerNote", () => {
  it("names each state of a message sent while the agent works", () => {
    expect(steerNote("pending", false, "legacy")).toBe("Waiting to be read");
    expect(steerNote("read", true, "legacy")).toBe("Sent while it was working");
    expect(steerNote("notDelivered", false, "legacy")).toBe("Not delivered");
    expect(steerNote("requeued", false, "legacy")).toMatch(/moved to the queue/);
    expect(steerNote("resent", false, "legacy")).toMatch(/sent again/);
  });

  it("falls back to the old wording for messages without a state", () => {
    expect(steerNote(undefined, true, "legacy")).toBe("legacy");
    expect(steerNote(undefined, false, "legacy")).toBe("Sent while it was working");
  });
});

describe("canResend", () => {
  it("applies until the message was sent again", () => {
    expect(canResend([msg("m", "notDelivered")], "m")).toBe(true);
    expect(canResend([msg("m", "resent")], "m")).toBe(false);
    expect(canResend([msg("m", "read")], "m")).toBe(false);
  });

  it("applies to a message that isn't loaded, and never without one", () => {
    expect(canResend([], "m")).toBe(true);
    expect(canResend([msg("m", "notDelivered")], undefined)).toBe(false);
  });
});
