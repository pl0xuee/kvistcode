import { afterEach, describe, expect, it, vi } from "vitest";

// Two tabs of the web app: separate module instances sharing one localStorage.
const data = new Map<string, string>();

async function tab() {
  vi.resetModules();
  return import("./drafts");
}

const stored = () => JSON.parse(data.get("armada.drafts") ?? "{}") as Record<string, string>;

afterEach(() => {
  vi.unstubAllGlobals();
  data.clear();
});

describe("drafts shared by several tabs", () => {
  it("a tab writes only the drafts it changed", async () => {
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => data.get(k) ?? null,
      setItem: (k: string, v: string) => void data.set(k, v),
      removeItem: (k: string) => void data.delete(k),
    });
    data.set("armada.drafts", JSON.stringify({ a: "old a", b: "old b" }));
    const one = await tab();
    const two = await tab();

    // Tab one sends a's draft and types in c; tab two types in b.
    one.setDraft("a", "");
    one.setDraft("c", "new c");
    one.flushDrafts();
    two.setDraft("b", "new b");
    two.flushDrafts();

    // Tab two's write keeps tab one's changes: a stays sent, c stays.
    expect(stored()).toEqual({ b: "new b", c: "new c" });

    // Closing tab one again later must not bring back its stale copy of b.
    one.flushDrafts();
    expect(stored()).toEqual({ b: "new b", c: "new c" });
  });

  it("picks up drafts another tab wrote, but keeps its own unsaved ones", async () => {
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => data.get(k) ?? null,
      setItem: (k: string, v: string) => void data.set(k, v),
      removeItem: (k: string) => void data.delete(k),
    });
    data.set("armada.drafts", JSON.stringify({ a: "old a", b: "old b" }));
    const one = await tab();
    const two = await tab();

    one.setDraft("b", "mine");
    two.setDraft("a", "");
    two.setDraft("b", "theirs");
    two.setDraft("d", "from two");
    two.flushDrafts();

    one.syncDraftsFromStorage();
    expect(one.getDraft("a")).toBe("");
    expect(one.getDraft("d")).toBe("from two");
    // Typed here and not written yet: ours wins in this tab.
    expect(one.getDraft("b")).toBe("mine");
  });

  it("keeps a big paste whole when the stored part is unchanged", async () => {
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => data.get(k) ?? null,
      setItem: (k: string, v: string) => void data.set(k, v),
      removeItem: (k: string) => void data.delete(k),
    });
    const one = await tab();
    const big = "x".repeat(30_000);
    one.setDraft("a", big);
    one.flushDrafts();
    one.syncDraftsFromStorage();
    expect(one.getDraft("a")).toHaveLength(30_000);
  });
});
