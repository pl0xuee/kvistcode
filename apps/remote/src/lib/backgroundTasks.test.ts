import { describe, expect, it, vi } from "vitest";
import {
  backgroundActive,
  backgroundDetail,
  backgroundPill,
  backgroundShort,
  parseBackground,
  statusWith,
  withSubagents,
} from "./background";
import { composerPlaceholders } from "./composerLogic";
import type { Agent } from "./types";

vi.mock("./controller", () => ({ activeBackend: () => null, handleAuthError: () => false, pushToast: () => {} }));
vi.mock("./router", () => ({ getRoute: () => ({ name: "fleet" }) }));
const { finishedAgents } = await import("./backgroundWork");

const agent = (extra: Partial<Agent> = {}): Agent =>
  ({ id: "a1", title: "A", status: "idle", archived: false, unread: true, rateLimited: false, pendingPermissions: 0, acknowledgedAt: null, lastActivityAt: 1000, projectPath: "/p", ...extra }) as Agent;

describe("background commands and helpers (the desktop's lib/background)", () => {
  it("reads the counts the server adds, and nothing else", () => {
    const got = parseBackground({
      agents: {
        a: { workflows: 0, working: 0, total: 0, commands: 1, helpers: 2, monitors: 0, path: "/secret" },
        b: { workflows: 0, working: 0, total: 0, commands: 0, helpers: 0, monitors: 0 },
      },
    });
    expect(got).toEqual({ a: { workflows: 0, working: 0, total: 0, subagents: 0, commands: 1, helpers: 2, monitors: 0 } });
  });

  it("says what is running in the background", () => {
    const b = parseBackground({ agents: { a: { commands: 1 } } }).a;
    expect(backgroundActive(b)).toBe(true);
    expect(backgroundShort(b)).toBe("1 command running in the background");
    expect(backgroundPill(b)).toBe("Turn finished · 1 command running");
    expect(backgroundDetail(b)).toBe("Its turn finished. 1 command is still running.");
    expect(statusWith(agent(), b)).toEqual({ status: "working", label: "1 command running in the background" });
    const two = parseBackground({ agents: { a: { commands: 1, helpers: 2 } } }).a;
    expect(backgroundShort(two)).toBe("1 command and 2 helpers running in the background");
    expect(backgroundDetail(two)).toBe("Its turn finished. 1 command and 2 helpers are still running.");
    expect(composerPlaceholders(agent(), "Claude", false, "1 command is still running")[0]).toBe(
      "Turn finished. 1 command is still running. Reply, or start something new…",
    );
  });

  it("doesn't count the desktop's helpers again as background agents", () => {
    const b = parseBackground({ agents: { a: { helpers: 1 } } }).a;
    expect(withSubagents(b, 1)).toBe(b);
  });

  it("everything finished when the tasks end", () => {
    const before = parseBackground({ agents: { a1: { commands: 1 } } });
    expect(finishedAgents(before, {}, { a1: agent() })).toEqual(["a1"]);
  });
});
