import { beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { seedAgents } from "./mock-data";
import type { Agent, PrStatus } from "./types";
import { useApp } from "@/store/app";
import { settledGroups } from "./agents";
import { archiveSettled } from "./actions";

const archived: [string, boolean][] = [];
let unmerged: string[] = [];
const asked: string[][] = [];
let refuse = new Set<string>();

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));
vi.mock("./api", () => ({
  api: {
    agentsWithUnmergedWork: async (ids: string[]) => {
      asked.push(ids);
      return ids.filter((id) => unmerged.includes(id));
    },
    archiveAgent: async (id: string, on: boolean) => {
      if (refuse.has(id)) throw new Error("no");
      archived.push([id, on]);
    },
  },
}));

const base = seedAgents()[0];
const ag = (id: string, over: Partial<Agent> = {}): Agent => ({
  ...base,
  id,
  title: id,
  status: "idle",
  archived: false,
  unread: false,
  pendingPermissions: 0,
  rateLimited: false,
  budgetHold: undefined,
  acknowledgedAt: null,
  parentId: null,
  worktree: true,
  lastActivityAt: 1,
  ...over,
});
const ids = (groups: Agent[][]) => groups.map((g) => g.map((a) => a.id));

describe("settledGroups", () => {
  it("takes quiet main agents with their helpers, and leaves busy, waiting and archived ones", () => {
    const list = [
      ag("quiet"),
      ag("helper", { parentId: "quiet" }),
      ag("busy", { status: "working" }),
      ag("asks", { status: "needs_permission", pendingPermissions: 1 }),
      ag("unread", { unread: true }),
      ag("gone", { archived: true }),
      ag("bg"),
    ];
    expect(ids(settledGroups(list, new Set(["bg"])))).toEqual([["quiet", "helper"]]);
  });

  it("leaves a main agent whose helper still works", () => {
    expect(ids(settledGroups([ag("main"), ag("h", { parentId: "main", status: "working" })]))).toEqual([]);
  });
});

describe("archiveSettled", () => {
  beforeEach(() => {
    archived.length = 0;
    unmerged = [];
    asked.length = 0;
    refuse = new Set();
    vi.mocked(toast).mockClear();
    const list = [ag("a"), ag("b"), ag("c"), ag("h", { parentId: "c" })];
    useApp.setState({ agents: Object.fromEntries(list.map((a) => [a.id, a])) });
  });
  const groups = () => settledGroups(Object.values(useApp.getState().agents));

  it("archives the groups, keeps the ones with unmerged work, and Undo restores them all", async () => {
    unmerged = ["h"];
    await archiveSettled(groups());
    expect(archived).toEqual([
      ["a", true],
      ["b", true],
    ]);
    const s = useApp.getState().agents;
    expect([s.a.archived, s.b.archived, s.c.archived, s.h.archived]).toEqual([true, true, false, false]);
    type Shown = [string, { description?: string; action: { onClick: () => void } }];
    const [title, opts] = vi.mocked(toast).mock.calls[0] as unknown as Shown;
    expect(title).toBe("Archived 2 agents");
    expect(opts.description).toBe("Kept 1 with unmerged work: “c”.");

    archived.length = 0;
    opts.action.onClick();
    await vi.waitFor(() => expect(archived).toHaveLength(2));
    expect(archived.every(([, on]) => !on)).toBe(true);
    expect(useApp.getState().agents.a.archived).toBe(false);
  });

  it("puts back an agent the core refused to archive", async () => {
    refuse = new Set(["b"]);
    await archiveSettled(groups());
    expect(useApp.getState().agents.b.archived).toBe(false);
    expect(useApp.getState().agents.a.archived).toBe(true);
    const [title, opts] = vi.mocked(toast).mock.calls[0] as unknown as [string, { description?: string }];
    expect(title).toBe("Archived 3 agents");
    expect(opts.description).toBe("1 agent couldn't be archived.");
  });

  it("doesn't ask git about merged agents", async () => {
    const s = useApp.getState().agents;
    useApp.setState({ agents: { ...s, a: { ...s.a, mergedAt: 5 } } });
    const pr = { number: 1, state: "merged" } as unknown as NonNullable<PrStatus["pr"]>;
    unmerged = ["a", "b"];
    await archiveSettled(groups(), { b: { state: "ok", reason: null, pr, fetchedAt: 1 } });
    expect(asked).toEqual([["c", "h"]]);
    expect(archived.map(([id]) => id)).toEqual(["a", "b", "c", "h"]);
  });

  it("leaves a group alone when one of it started working meanwhile", async () => {
    const before = groups();
    const s = useApp.getState().agents;
    useApp.setState({ agents: { ...s, h: { ...s.h, status: "working" } } });
    await archiveSettled(before);
    expect(archived.map(([id]) => id)).toEqual(["a", "b"]);
  });

  it("says so when there is nothing to archive", async () => {
    await archiveSettled([]);
    expect(vi.mocked(toast)).toHaveBeenCalledWith("No settled agents to archive");
    expect(archived).toEqual([]);
  });
});
