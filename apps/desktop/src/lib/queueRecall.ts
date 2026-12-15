// Up on an empty composer takes the newest queued message back. The queue in the store only updates once
// the server's event arrives, so the composer remembers what it already took (or is taking) back.
import type { QueuedPrompt } from "@/lib/types";

export class QueueRecall {
  /** Ids taken back (or being taken back) that may still show in the queue. */
  private taken = new Set<string>();
  private busy = false;

  /** The message to take back now, or null (nothing left, or a take-back is still running: wait for it). */
  next(queue: QueuedPrompt[]): QueuedPrompt | null {
    if (this.busy) return null;
    // Forget ids the queue no longer shows.
    for (const id of this.taken) if (!queue.some((q) => q.id === id)) this.taken.delete(id);
    for (let i = queue.length - 1; i >= 0; i--) if (!this.taken.has(queue[i].id)) return queue[i];
    return null;
  }

  /** Takes `q` back with `remove`; a second call meanwhile gets nothing from `next`. */
  async take<T>(q: QueuedPrompt, remove: () => Promise<T>): Promise<T> {
    this.busy = true;
    this.taken.add(q.id);
    try {
      return await remove();
    } catch (e) {
      // Still queued: it can be taken again.
      this.taken.delete(q.id);
      throw e;
    } finally {
      this.busy = false;
    }
  }
}
