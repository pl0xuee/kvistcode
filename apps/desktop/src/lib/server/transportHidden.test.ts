import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { configureServer, reconnectDelay, serverEvents } from "./transport";

// A tab in the background: its sounds and notifications come over the event stream, so a drop
// must be followed by a reconnect there too (with a longer backoff), not wait for the tab to show.

class FakeDocument extends EventTarget {
  hidden = true;
}

let doc: FakeDocument;
let fetchMock: ReturnType<typeof vi.fn>;

function stream(chunks: string[], keepOpen = false): Response {
  const enc = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(c) {
      for (const ch of chunks) c.enqueue(enc.encode(ch));
      if (!keepOpen) c.close();
    },
  });
  return new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } });
}

beforeEach(() => {
  vi.useFakeTimers();
  doc = new FakeDocument();
  vi.stubGlobal("document", doc);
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  configureServer({ token: "tok-owner-123", level: "full", commands: {} });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("event stream in a hidden tab", () => {
  it("reconnects after a drop, later than a shown tab would", async () => {
    const events: unknown[] = [];
    fetchMock
      .mockResolvedValueOnce(stream(['data: {"type":"a"}\n\n']))
      .mockResolvedValueOnce(stream(['data: {"type":"attention"}\n\n'], true));
    const stop = serverEvents((e) => events.push(e));
    await vi.advanceTimersByTimeAsync(0);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    // A shown tab would be back after a second; a hidden one waits a little longer...
    await vi.advanceTimersByTimeAsync(1500);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    // ...but does come back while still hidden, so the background alert arrives.
    await vi.advanceTimersByTimeAsync(1000);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(events).toEqual([{ type: "a" }, { type: "attention" }]);
    stop();
  });

  it("tries at once when the tab is shown again", async () => {
    fetchMock.mockResolvedValueOnce(stream([])).mockResolvedValueOnce(stream([], true));
    const stop = serverEvents(() => {});
    await vi.advanceTimersByTimeAsync(100);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    doc.hidden = false;
    doc.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(0);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    stop();
  });

  it("backs off to one attempt every two minutes, not a poll", () => {
    expect(reconnectDelay(1, true, false)).toBe(2000);
    expect(reconnectDelay(20, true, false)).toBe(120_000);
    expect(reconnectDelay(20, true, true)).toBe(120_000);
    // A shown tab keeps its quicker backoff.
    expect(reconnectDelay(1, false, false)).toBe(1000);
    expect(reconnectDelay(20, false, false)).toBe(15_000);
    expect(reconnectDelay(20, false, true)).toBe(1000);
  });
});
