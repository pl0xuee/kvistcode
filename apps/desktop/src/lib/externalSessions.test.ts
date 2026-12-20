import { describe, expect, it } from "vitest";
import { canOpenInTerminal } from "./externalSessions";

describe("canOpenInTerminal", () => {
  it("offers Claude and Codex sessions", () => {
    expect(canOpenInTerminal({ provider: "claude", sessionId: "abc-123", status: "idle" })).toBe(true);
    expect(canOpenInTerminal({ provider: "codex", sessionId: "abc-123", status: "stopped" })).toBe(true);
  });
  it("offers nothing without a known, safe session id", () => {
    expect(canOpenInTerminal({ provider: "claude", sessionId: null, status: "idle" })).toBe(false);
    expect(canOpenInTerminal({ provider: "claude", sessionId: "a; rm -rf ~", status: "idle" })).toBe(false);
    expect(canOpenInTerminal({ provider: "claude", sessionId: "-x", status: "idle" })).toBe(false);
  });
  it("offers nothing for other providers", () => {
    expect(canOpenInTerminal({ provider: "grok", sessionId: "abc", status: "idle" })).toBe(false);
  });
  it("offers nothing while the agent works", () => {
    for (const status of ["working", "starting", "needs_permission"] as const) {
      expect(canOpenInTerminal({ provider: "claude", sessionId: "abc", status })).toBe(false);
    }
  });
});
