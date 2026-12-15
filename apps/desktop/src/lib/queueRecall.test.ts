import { describe, expect, it } from "vitest";
import type { QueuedPrompt } from "./types";
import { QueueRecall } from "./queueRecall";

const q = (id: string): QueuedPrompt => ({ id, text: id, attachments: 0 });

describe("taking queued messages back with Up", () => {
  it("a second press while the first is out asks for nothing", async () => {
    const r = new QueueRecall();
    const queue = [q("a"), q("b")];
    let done!: (v: string) => void;
    const first = r.next(queue)!;
    expect(first.id).toBe("b");
    const out = r.take(first, () => new Promise<string>((res) => (done = res)));
    // Pressed again before the answer: the same message is never asked for twice.
    expect(r.next(queue)).toBeNull();
    done("b");
    await expect(out).resolves.toBe("b");
  });

  it("after a take-back, the next press takes the next message even before the queue updates", async () => {
    const r = new QueueRecall();
    const queue = [q("a"), q("b")];
    await r.take(r.next(queue)!, () => Promise.resolve(null));
    expect(r.next(queue)?.id).toBe("a");
    // Once the queue no longer shows it, it is forgotten.
    expect(r.next([q("a")])?.id).toBe("a");
    expect(r.next([])).toBeNull();
  });

  it("a failed take-back can be tried again", async () => {
    const r = new QueueRecall();
    const queue = [q("a")];
    await expect(r.take(r.next(queue)!, () => Promise.reject(new Error("offline")))).rejects.toThrow("offline");
    expect(r.next(queue)?.id).toBe("a");
  });
});
