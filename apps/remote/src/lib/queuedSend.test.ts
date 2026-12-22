import { describe, expect, it } from "vitest";
import { conversationPending, queueSending, reconcilePending } from "./composerLogic";
import type { PendingPrompt } from "./store";
import type { QueuedPrompt } from "./types";

const p = (id: string, text: string, extra: Partial<PendingPrompt> = {}): PendingPrompt => ({
  id,
  text,
  ts: 0,
  failed: false,
  sent: false,
  attachments: [],
  key: `k-${id}`,
  progress: null,
  afterSeq: 10,
  ...extra,
});
const q = (id: string, text: string): QueuedPrompt => ({ id, text, attachments: 0 });

// A message queued mid-turn used to show as a bubble in the conversation first, and once Kvistcode confirmed it
// that bubble went and the queue above the box got it: the conversation jumped by the bubble's height.
describe("a message queued behind the running turn", () => {
  it("is not a bubble in the conversation while it is being sent", () => {
    const queued = p("p1", "after this, run the tests", { mode: "queue" });
    const steered = p("p2", "also check the logs", { mode: "deliver" });
    const idle = p("p3", "hello");
    expect(conversationPending([queued, steered, idle])).toEqual([steered, idle]);
  });

  it("stays in the conversation when the send failed (its Retry is there)", () => {
    const failed = p("p1", "after this", { mode: "queue", failed: true });
    expect(conversationPending([failed])).toEqual([failed]);
  });

  it("keeps the same list when nothing is being queued (no needless re-render)", () => {
    const list = [p("p1", "hi"), p("p2", "more", { mode: "deliver" })];
    expect(conversationPending(list)).toBe(list);
  });

  it("waits in the queue at once, before Kvistcode lists it", () => {
    const queued = p("p1", "after this", { mode: "queue" });
    expect(queueSending([queued], [])).toEqual([queued]);
    expect(queueSending([queued], undefined)).toEqual([queued]);
  });

  it("is counted once when the queue arrives before the reply to the send", () => {
    // The live event with the queue usually beats the HTTP reply: the send isn't `sent` yet.
    const queued = p("p1", " after this ", { mode: "queue" });
    expect(queueSending([queued], [q("srv1", "after this")])).toEqual([]);
    // And reconciling still waits for the reply, as before.
    expect(reconcilePending([queued], [], [q("srv1", "after this")])).toEqual([queued]);
    const sent = { ...queued, sent: true };
    expect(reconcilePending([sent], [], [q("srv1", "after this")])).toEqual([]);
  });

  it("matches one queued entry per send when the same text is queued twice", () => {
    const a = p("p1", "again", { mode: "queue" });
    const b = p("p2", "again", { mode: "queue" });
    expect(queueSending([a, b], [q("srv1", "again")])).toEqual([b]);
    expect(queueSending([a, b], [q("srv1", "again"), q("srv2", "again")])).toEqual([]);
  });

  it("ignores sends that go into the running turn, or failed", () => {
    const steered = p("p1", "now", { mode: "deliver" });
    const failed = p("p2", "later", { mode: "queue", failed: true });
    expect(queueSending([steered, failed], [])).toEqual([]);
  });
});
