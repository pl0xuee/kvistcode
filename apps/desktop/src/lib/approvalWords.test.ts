import { describe, expect, it } from "vitest";
import { optionLabel, optionTooltip, resolvedLabel, sameAsCommand } from "./approvalWords";
import type { PermissionOption } from "./types";

const labels = (options: PermissionOption[]) => options.map((o) => optionLabel(o, options));

describe("approval words", () => {
  it("say Allow once / Always allow / Deny for Claude's options", () => {
    const options: PermissionOption[] = [
      { id: "yes", name: "Yes", kind: "allow_once" },
      { id: "yes-all", name: "Yes, allow all edits this session", kind: "allow_always" },
      { id: "no", name: "No, and tell Claude what to do", kind: "reject_once" },
    ];
    expect(labels(options)).toEqual(["Allow once", "Allow all edits this session", "Deny"]);
    expect(optionTooltip(options[0], options)).toBe("Yes");
    expect(labels([{ id: "a", name: "Always Allow", kind: "allow_always" }])).toEqual(["Always allow"]);
  });

  it("keep the scope of an always and tell Codex's two denials apart", () => {
    const options: PermissionOption[] = [
      { id: "accept", name: "Allow", kind: "allow_once" },
      { id: "acceptForSession", name: "Allow for this session", kind: "allow_always" },
      { id: "acceptAlways", name: "Always allow", kind: "allow_always" },
      { id: "decline", name: "Deny", kind: "reject_once" },
      { id: "cancel", name: "Deny and stop", kind: "reject_always" },
    ];
    expect(labels(options)).toEqual(["Allow once", "Allow for this session", "Always allow", "Deny", "Deny and stop"]);
    expect(optionTooltip(options[3], options)).toBeUndefined();
    expect(labels([{ id: "s", name: "Always allow pnpm prisma", kind: "allow_always" }])).toEqual([
      "Always allow pnpm prisma",
    ]);
  });

  it("keep a provider's name they can't reword, or that two options would share", () => {
    const odd: PermissionOption[] = [{ id: "x", name: "Yes, and don't ask again for npm test", kind: "allow_always" }];
    expect(labels(odd)).toEqual(["Yes, and don't ask again for npm test"]);
    const twins: PermissionOption[] = [
      { id: "a", name: "Allow read", kind: "allow_once" },
      { id: "b", name: "Allow write", kind: "allow_once" },
    ];
    expect(labels(twins)).toEqual(["Allow read", "Allow write"]);
    expect(labels([{ id: "r", name: "Reject always", kind: "reject_always" }])).toEqual(["Deny"]);
  });

  it("know when a title only repeats the command", () => {
    expect(sameAsCommand("Run npm test", "npm test")).toBe(true);
    expect(sameAsCommand("npm test", "npm test")).toBe(true);
    expect(sameAsCommand("Run the tests", "npm test")).toBe(false);
    expect(sameAsCommand("Run npm test", null)).toBe(false);
  });
});

describe("resolved approval words", () => {
  it("say what was chosen, and that Codex's Deny and stop stopped the turn", () => {
    expect(resolvedLabel({ id: "yes", name: "Yes", kind: "allow_once" })).toBe("Allowed once");
    expect(resolvedLabel({ id: "a", name: "Always allow", kind: "allow_always" })).toBe("Always allowed");
    expect(resolvedLabel({ id: "s", name: "Allow for this session", kind: "allow_always" })).toBe(
      "Allowed this session",
    );
    expect(resolvedLabel({ id: "decline", name: "Deny", kind: "reject_once" })).toBe("Denied");
    expect(resolvedLabel({ id: "cancel", name: "Deny and stop", kind: "reject_always" })).toBe("Denied and stopped");
    expect(resolvedLabel({ id: "n", name: "Always deny", kind: "reject_always" })).toBe("Always denied");
  });
});
