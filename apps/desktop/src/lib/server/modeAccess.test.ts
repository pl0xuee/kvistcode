import { describe, expect, it } from "vitest";
import { canLaunchIn, canPickMode } from "./modeAccess";

const phone = { token: "t", level: "phone" as const, commands: {} };
const full = { token: "t", level: "full" as const, commands: {} };

describe("modes a phone-level browser may pick", () => {
  it("only asking modes there; anything in the app, the mock and full pairings", () => {
    for (const v of ["default", "plan", "untrusted", "ask"]) expect(canPickMode(v, "server", phone)).toBe(true);
    for (const v of ["bypassPermissions", "acceptEdits", "on-request", "never", "full-access", "auto", "yolo"])
      expect(canPickMode(v, "server", phone)).toBe(false);
    expect(canPickMode("bypassPermissions", "server", full)).toBe(true);
    expect(canPickMode("bypassPermissions", "tauri", null)).toBe(true);
    expect(canPickMode("full-access", "mock", null)).toBe(true);
  });

  it("launches: never Full access, Run without asking only as the default", () => {
    expect(canLaunchIn("ask", "auto", "server", phone)).toBe(true);
    expect(canLaunchIn("auto", "auto", "server", phone)).toBe(true);
    expect(canLaunchIn("auto", "ask", "server", phone)).toBe(false);
    expect(canLaunchIn("full", "full", "server", phone)).toBe(false);
    expect(canLaunchIn("full", "ask", "server", full)).toBe(true);
    expect(canLaunchIn("full", "ask", "tauri", null)).toBe(true);
  });
});
