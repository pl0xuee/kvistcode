import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { configureServer, onServerFirstConnect, onServerResync, serverEvents } from "./transport";

function stream(keepOpen: boolean): Response {
  const body = new ReadableStream<Uint8Array>({
    start(c) {
      if (!keepOpen) c.close();
    },
  });
  return new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } });
}

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  configureServer({ token: "tok-owner-123", level: "phone", commands: {} });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("serverEvents first connection", () => {
  it("tells first-connect listeners once, and resyncs on later connections", async () => {
    vi.useFakeTimers();
    try {
      const first = vi.fn();
      const resyncs = vi.fn();
      const offFirst = onServerFirstConnect(first);
      const offResync = onServerResync(resyncs);
      fetchMock.mockResolvedValueOnce(stream(false)).mockResolvedValueOnce(stream(true));
      const stop = serverEvents(() => {});
      await vi.advanceTimersByTimeAsync(0);
      expect(first).toHaveBeenCalledTimes(1);
      expect(resyncs).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1100);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(first).toHaveBeenCalledTimes(1);
      expect(resyncs).toHaveBeenCalledTimes(1);
      stop();
      offFirst();
      offResync();
    } finally {
      vi.useRealTimers();
    }
  });
});
