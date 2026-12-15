import { beforeEach, describe, expect, it, vi } from "vitest";
import { seedAgents } from "@/lib/mock-data";
import type { TimelineItem } from "@/lib/types";

const msg = (agentId: string, seq: number): TimelineItem => ({
  id: `i${seq}`,
  agentId,
  seq,
  ts: seq,
  kind: "agent_message",
  text: `m${seq}`,
});

const range = (agentId: string, from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, k) => msg(agentId, from + k));

async function fresh() {
  vi.resetModules();
  const { api } = await import("@/lib/api");
  const app = await import("./app");
  const agent = seedAgents()[0];
  app.useApp.setState({ agents: { [agent.id]: agent } });
  const pages: TimelineItem[][] = [];
  vi.spyOn(api, "listItems").mockImplementation(() => Promise.resolve(pages.shift()!));
  return { useApp: app.useApp, PAGE_SIZE: app.PAGE_SIZE, id: agent.id, pages };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("a forced tail refetch after the stream was down", () => {
  it("drops what came before a gap and lets the middle page in", async () => {
    const { useApp, PAGE_SIZE, id, pages } = await fresh();
    pages.push(range(id, 1, 10));
    await useApp.getState().ensureItems(id);
    expect(useApp.getState().hasOlder[id]).toBe(false);

    // More than a page arrived meanwhile: seq 11..60 is not in the new tail.
    const tail = range(id, 61, 60 + PAGE_SIZE);
    pages.push(tail);
    await useApp.getState().ensureItems(id, true);
    expect(useApp.getState().items[id].map((i) => i.seq)).toEqual(tail.map((i) => i.seq));
    expect(useApp.getState().hasOlder[id]).toBe(true);

    // Scrolling up loads the middle, right before the tail.
    pages.push(range(id, 11, 60));
    await useApp.getState().loadOlder(id, 50);
    const seqs = useApp.getState().items[id].map((i) => i.seq);
    expect(seqs.slice(0, 51)).toEqual(range(id, 11, 61).map((i) => i.seq));
  });

  it("keeps older items when the new tail overlaps them", async () => {
    const { useApp, PAGE_SIZE, id, pages } = await fresh();
    pages.push(range(id, 1, 10));
    await useApp.getState().ensureItems(id);
    pages.push(range(id, 5, 4 + PAGE_SIZE));
    await useApp.getState().ensureItems(id, true);
    const list = useApp.getState().items[id];
    expect(list[0].seq).toBe(1);
    expect(list).toHaveLength(4 + PAGE_SIZE);
    expect(useApp.getState().hasOlder[id]).toBe(false);
  });

  it("keeps older items when the refetch is not a full page", async () => {
    const { useApp, id, pages } = await fresh();
    pages.push(range(id, 1, 10));
    await useApp.getState().ensureItems(id);
    pages.push(range(id, 12, 20));
    await useApp.getState().ensureItems(id, true);
    expect(useApp.getState().items[id][0].seq).toBe(1);
    expect(useApp.getState().hasOlder[id]).toBe(false);
  });
});
