// Drafts of agents that no longer exist are dropped when the drafts are written, but only once the agent
// list was loaded: before that it holds just the agents that events brought in.
import { afterEach, describe, expect, it, vi } from "vitest";
import { seedAgents } from "@/lib/mock-data";
import type { Agent } from "@/lib/types";

const data = new Map<string, string>();
const stored = () => JSON.parse(data.get("armada.drafts") ?? "{}") as Record<string, string>;
const agent = (id: string): Agent => ({ ...seedAgents()[0], id });

async function fresh() {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => void data.set(k, v),
    removeItem: (k: string) => void data.delete(k),
  });
  const drafts = await import("./drafts");
  const app = await import("@/store/app");
  return { ...drafts, ...app };
}

afterEach(() => {
  vi.unstubAllGlobals();
  data.clear();
});

describe("drafts of agents that are gone", () => {
  it("are kept while the first load hasn't worked, even when events brought in an agent", async () => {
    data.set("armada.drafts", JSON.stringify({ a1: "first draft", a2: "second draft" }));
    const { flushDrafts, getDraft, useApp } = await fresh();
    // The stream is up but the state didn't load (the page says it couldn't start).
    useApp.setState({ booted: false, bootError: "server not ready" });
    useApp.getState().applyEvents([{ type: "agent_updated", agent: agent("a9") }]);
    expect(Object.keys(useApp.getState().agents)).toEqual(["a9"]);
    flushDrafts();
    expect(stored()).toEqual({ a1: "first draft", a2: "second draft" });
    expect(getDraft("a2")).toBe("second draft");
  });

  it("are dropped once the agents are loaded, except one whose delete can still be undone", async () => {
    data.set("armada.drafts", JSON.stringify({ a1: "first draft", a2: "second draft", a3: "third draft" }));
    const { flushDrafts, getDraft, suppressAgent, useApp } = await fresh();
    suppressAgent("a3", true);
    useApp.setState({ booted: true, agents: { a1: agent("a1") } });
    flushDrafts();
    expect(stored()).toEqual({ a1: "first draft", a3: "third draft" });
    expect(getDraft("a2")).toBe("");
  });
});
