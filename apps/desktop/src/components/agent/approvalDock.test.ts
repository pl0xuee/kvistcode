// The dock and the keyboard must agree: the button shown first, with the A hint, is the option the A key picks.
import { describe, expect, it, vi } from "vitest";
import type { PermissionOption, TimelineItem } from "@/lib/types";

vi.mock("@/lib/api", () => ({ api: {} }));

const { dockChoices, dockMore } = await import("./ApprovalDock");
const { permissionKeyOptions } = await import("../timeline/usePermissionKeys");

type PermissionItem = Extract<TimelineItem, { kind: "permission" }>;

const PLAN_OPTIONS: PermissionOption[] = [
  { id: "exit-plan-accept-edits", name: "Yes, auto-accept edits", kind: "allow_always" },
  { id: "exit-plan-default", name: "Yes, manually approve edits", kind: "allow_once" },
  { id: "reject", name: "No, keep planning", kind: "reject_once" },
];

const permission = (extra: Partial<PermissionItem> = {}): PermissionItem =>
  ({
    id: "i1", agentId: "a", seq: 1, ts: 1, kind: "permission", requestId: "r", title: "Run npm test",
    toolKind: "execute", command: "npm test", diffs: [], resolution: null,
    options: [
      { id: "yes", name: "Yes", kind: "allow_once" },
      { id: "yes-all", name: "Yes, allow all edits this session", kind: "allow_always" },
      { id: "no", name: "No, and tell Claude what to do", kind: "reject_once" },
    ],
    ...extra,
  }) as PermissionItem;

describe("the approval dock", () => {
  it("leads a plan with the option the A key approves", () => {
    const item = permission({ options: PLAN_OPTIONS, plan: "# Cache search" });
    const choices = dockChoices(item);
    expect(choices[0].option).toBe(permissionKeyOptions(item).allow);
    expect(choices.map((c) => [c.label, c.tone])).toEqual([
      ["Approve · review each edit", "warn"],
      ["Approve · auto-accept edits", "secondary"],
      ["Keep planning", "secondary"],
    ]);
    expect(choices[choices.length - 1].option).toBe(permissionKeyOptions(item).deny);
  });

  it("shows only the primary way to approve a plan in a tile", () => {
    const item = permission({ options: PLAN_OPTIONS, plan: "# Cache search" });
    expect(dockChoices(item, true).map((c) => c.label)).toEqual(["Approve · review each edit", "Keep planning"]);
  });

  it("puts the other ways to approve a plan in the menu, not in a row of buttons", () => {
    const options: PermissionOption[] = [
      { id: "exit-plan-auto", name: "Yes, and use auto mode", kind: "allow_always" },
      ...PLAN_OPTIONS.slice(0, 2),
      { id: "exit-plan-clear-auto", name: "Yes, clear context and use auto mode", kind: "allow_always" },
      PLAN_OPTIONS[2],
    ];
    const item = permission({ options, plan: "# Cache search" });
    expect(dockChoices(item).map((c) => c.label)).toEqual([
      "Approve · review each edit",
      "Approve · auto mode",
      "Keep planning",
    ]);
    expect(dockMore(item).map((c) => c.label)).toEqual(["Approve · auto-accept edits", "Fresh context · auto mode"]);
    expect(dockMore(item, true).map((c) => c.label)).toEqual([
      "Approve · auto mode",
      "Approve · auto-accept edits",
      "Fresh context · auto mode",
    ]);
    expect(dockMore(permission())).toEqual([]);
  });

  it("gives no plan option the A key when none is an allow once", () => {
    const item = permission({ options: [PLAN_OPTIONS[0], PLAN_OPTIONS[2]], plan: "# Cache search" });
    expect(permissionKeyOptions(item).allow).toBeUndefined();
    expect(dockChoices(item)[0].option.id).toBe("exit-plan-accept-edits");
  });

  it("leads any other approval with allow once, in the same words everywhere", () => {
    const item = permission();
    const choices = dockChoices(item);
    expect(choices[0].option).toBe(permissionKeyOptions(item).allow);
    expect(choices.map((c) => [c.label, c.tooltip, c.tone])).toEqual([
      ["Allow once", "Yes", "warn"],
      ["Allow all edits this session", "Yes, allow all edits this session", "secondary"],
      ["Deny", "No, and tell Claude what to do", "danger"],
    ]);
  });
});

describe("the approval dock in a narrow tile", () => {
  it("has short labels for the long buttons, and only where they can't be mistaken", () => {
    const plan = permission({ options: PLAN_OPTIONS, plan: "# Cache search" });
    expect(dockChoices(plan, true).map((c) => c.short)).toEqual(["Approve", undefined]);
    expect(dockChoices(permission()).map((c) => c.short)).toEqual(["Allow", "This session", undefined]);
    const always: PermissionOption = { id: "a", name: "Always allow `pnpm prisma`", kind: "allow_always" };
    expect(dockChoices(permission({ options: [always] }))[0].short).toBe("Always");
    // Without an always-allow beside it, "Allow once" keeps its name.
    const once: PermissionOption = { id: "o", name: "Allow once", kind: "allow_once" };
    expect(dockChoices(permission({ options: [once] }))[0].short).toBeUndefined();
    // Codex's two ways to always allow keep their full names.
    const codex = permission({
      options: [
        { id: "acceptForSession", name: "Allow for this session", kind: "allow_always" },
        { id: "acceptAlways", name: "Always allow", kind: "allow_always" },
      ],
    });
    expect(dockChoices(codex).map((c) => c.short)).toEqual([undefined, undefined]);
  });
});
