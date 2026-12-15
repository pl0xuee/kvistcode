import { describe, expect, it } from "vitest";
import { applyStateJournal, newStateJournal } from "./stateJournal";
import type { Agent, ProjectLayout, RemoteAccount } from "./types";

const agent = (id: string, updatedAt: number) => ({ id, title: id, updatedAt, lastActivityAt: 0 }) as unknown as Agent;
const account = (id: string, name: string) => ({ id, name, provider: "claude", color: "#000" }) as RemoteAccount;
const layout = (order: string[]): ProjectLayout => ({ customOrder: true, order, sections: [] });

describe("events seen while the state loads", () => {
  it("are applied on top of the older snapshot", () => {
    const j = newStateJournal();
    j.updated.set("a", agent("a", 20));
    j.removed.add("gone");
    j.accounts.set("acc1", account("acc1", "Renamed"));
    j.accounts.set("acc2", null);
    j.accounts.set("acc3", account("acc3", "New"));
    j.projectLayout = layout(["/b", "/a"]);
    const out = applyStateJournal(j, {
      agents: { a: agent("a", 10), gone: agent("gone", 10) },
      accounts: { acc1: account("acc1", "Old"), acc2: account("acc2", "Removed") },
      projectLayout: layout(["/a", "/b"]),
    });
    expect(out.agents.a.updatedAt).toBe(20);
    expect(out.agents.gone).toBeUndefined();
    expect(Object.keys(out.accounts).sort()).toEqual(["acc1", "acc3"]);
    expect(out.accounts.acc1.name).toBe("Renamed");
    expect(out.projectLayout.order).toEqual(["/b", "/a"]);
  });

  it("leave the snapshot alone when none arrived, and never replace a newer agent", () => {
    const j = newStateJournal();
    j.updated.set("a", agent("a", 5));
    const snapLayout = layout(["/a"]);
    const out = applyStateJournal(j, {
      agents: { a: agent("a", 10) },
      accounts: { acc1: account("acc1", "Kept") },
      projectLayout: snapLayout,
    });
    expect(out.agents.a.updatedAt).toBe(10);
    expect(out.accounts.acc1.name).toBe("Kept");
    expect(out.projectLayout).toBe(snapLayout);
  });
});
