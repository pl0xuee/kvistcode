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
  return { useApp: app.useApp, PAGE_SIZE: app.PAGE_SIZE, id: agent.id, listItems: vi.spyOn(api, "listItems") };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("an older page that answers after a refetch started the list over", () => {
  it("is dropped instead of leaving a hole in the middle", async () => {
    const { useApp, PAGE_SIZE, id, listItems } = await fresh();
    const first = range(id, 1001, 1000 + PAGE_SIZE);
    listItems.mockResolvedValueOnce(first);
    await useApp.getState().ensureItems(id);
    expect(useApp.getState().hasOlder[id]).toBe(true);

    // Scrolling up asks for what comes before seq 1001...
    let answer!: (items: TimelineItem[]) => void;
    listItems.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    const older = useApp.getState().loadOlder(id, 50);

    // ...while the stream reconnects and more than a page arrived: the list starts over from the new tail.
    const tail = range(id, 2001, 2000 + PAGE_SIZE);
    listItems.mockResolvedValueOnce(tail);
    await useApp.getState().ensureItems(id, true);
    expect(useApp.getState().items[id][0].seq).toBe(2001);

    answer(range(id, 951, 1000));
    await older;
    // Seq 951..1000 belongs before 1001, which isn't loaded any more: the list stays whole.
    expect(useApp.getState().items[id].map((i) => i.seq)).toEqual(tail.map((i) => i.seq));
    expect(useApp.getState().hasOlder[id]).toBe(true);
    expect(useApp.getState().olderLoading[id]).toBeUndefined();

    // The next scroll up pages in right before the new tail.
    listItems.mockResolvedValueOnce(range(id, 1951, 2000));
    await useApp.getState().loadOlder(id, 50);
    expect(useApp.getState().items[id][0].seq).toBe(1951);
    expect(listItems).toHaveBeenLastCalledWith(id, { beforeSeq: 2001, limit: 50 });
  });
});
