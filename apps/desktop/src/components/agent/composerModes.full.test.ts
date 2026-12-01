import { describe, expect, it } from "vitest";
import type { Agent, ConfigOption } from "@/lib/types";
import { currentPlainMode, isFullAccess, plainConfigOptions } from "./composerModes";

const opt = (id: string, current: string, values: [string, string][]): ConfigOption => ({
  id,
  name: id === "approval" ? "Approvals" : "Mode",
  category: "mode",
  currentValue: current,
  options: values.map(([value, name]) => ({ value, name, description: null })),
});
const agentOf = (provider: Agent["provider"], permissionMode: string | null, configOptions: ConfigOption[]) =>
  ({ provider, permissionMode, configOptions }) as unknown as Agent;

const CODEX = (current: string) =>
  opt("approval", current, [
    ["on-request", "Run without asking"],
    ["untrusted", "Ask first"],
    ["never", "Sandbox only"],
    ["full-access", "Full access"],
  ]);
const AGY = (current: string) =>
  opt("mode", current, [
    ["default", "Default"],
    ["accept-edits", "Accept edits"],
    ["auto", "Auto"],
    ["plan", "Plan"],
  ]);

describe("Full access in the mode menu", () => {
  it("names Codex's choices by what they do, under one Permissions heading", () => {
    const [o] = plainConfigOptions(agentOf("codex", "full", [CODEX("full-access")]));
    expect(o.name).toBe("Permissions");
    expect(o.options.map((c) => c.name)).toEqual(["Run without asking", "Ask first", "Sandbox only", "Full access"]);
    expect(o.options[3].description).toContain("including the network");
  });

  it("shows Antigravity's accept-edits as Full access only for a full-access agent", () => {
    const full = plainConfigOptions(agentOf("gemini", "full", [AGY("accept-edits")]))[0];
    expect(full.options[1].name).toBe("Full access");
    const plain = plainConfigOptions(agentOf("gemini", "auto", [AGY("accept-edits")]))[0];
    expect(plain.options[1].name).toBe("Edit without asking");
  });

  it("is Full access only while the agent is still in it", () => {
    expect(isFullAccess(agentOf("codex", "full", [CODEX("full-access")]))).toBe(true);
    expect(isFullAccess(agentOf("codex", "auto", [CODEX("on-request")]))).toBe(false);
    expect(isFullAccess(agentOf("gemini", "full", [AGY("accept-edits")]))).toBe(true);
    // Claude started with Full access but switched to Ask first.
    const claude = (v: string) =>
      agentOf("claude", "full", [
        opt("mode", v, [
          ["default", "Ask"],
          ["bypassPermissions", "Bypass"],
        ]),
      ]);
    expect(isFullAccess(claude("bypassPermissions"))).toBe(true);
    expect(isFullAccess(claude("default"))).toBe(false);
    expect(currentPlainMode(claude("default"))).toBe("ask");
    // Not connected yet: no options, still full.
    expect(isFullAccess(agentOf("claude", "full", []))).toBe(true);
  });
});
