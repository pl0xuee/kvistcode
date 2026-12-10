import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TOKEN_KEY, TOKEN_SCOPE_KEY } from "./auth";
import {
  canInvoke,
  configureServer,
  handleMessage,
  NEEDS_FULL,
  NOT_AVAILABLE,
  onServerResync,
  serverEvents,
  serverInvoke,
  SseParser,
} from "./transport";

function memoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    get length() {
      return m.size;
    },
    clear: () => m.clear(),
    getItem: (k) => m.get(k) ?? null,
    key: (i) => [...m.keys()][i] ?? null,
    removeItem: (k) => void m.delete(k),
    setItem: (k, v) => void m.set(k, String(v)),
  };
}

const reload = vi.fn();
let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.stubGlobal("localStorage", memoryStorage());
  vi.stubGlobal("location", { reload, origin: "http://server:8080", pathname: "/desktop/", search: "", hash: "" });
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  reload.mockReset();
  configureServer({
    token: "tok-owner-123",
    level: "phone",
    commands: { get_state: "phone", send_prompt: "phone", create_agent: "full" },
  });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("serverInvoke", () => {
  it("posts the arguments as JSON with the bearer token, never a cookie", async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ agents: [] }), { status: 200 }));
    await expect(serverInvoke("send_prompt", { agentId: "a1", text: "hi" })).resolves.toEqual({ agents: [] });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("/api/invoke/send_prompt");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("omit");
    expect(init.cache).toBe("no-store");
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok-owner-123");
    // A prompt also carries its idempotency key (./idempotency.ts).
    expect(JSON.parse(init.body as string)).toEqual({ agentId: "a1", text: "hi", idempotencyKey: expect.any(String) });
  });

  it("sends an empty object when there are no arguments, and resolves null for an empty body", async () => {
    fetchMock.mockResolvedValue(new Response("", { status: 200 }));
    await expect(serverInvoke("get_state")).resolves.toBeNull();
    expect((fetchMock.mock.calls[0] as [string, RequestInit])[1].body).toBe("{}");
  });

  it("rejects a command the server doesn't serve without a request", async () => {
    await expect(serverInvoke("voice_start")).rejects.toBe(NOT_AVAILABLE);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(canInvoke("voice_start")).toBe(false);
  });

  it("rejects a full-access command on a phone-level pairing without a request", async () => {
    expect(canInvoke("create_agent")).toBe(false);
    await expect(serverInvoke("create_agent", { req: {} })).rejects.toBe(NEEDS_FULL);
    expect(fetchMock).not.toHaveBeenCalled();
    configureServer({ token: "t", level: "full", commands: { create_agent: "full" } });
    expect(canInvoke("create_agent")).toBe(true);
  });

  it("rejects with the server's error as a plain string, like Tauri", async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ error: "No such agent" }), { status: 400 }));
    await expect(serverInvoke("get_state")).rejects.toBe("No such agent");
    fetchMock.mockResolvedValue(new Response("oops", { status: 500 }));
    await expect(serverInvoke("get_state")).rejects.toBe("Request failed (500)");
    fetchMock.mockRejectedValue(new TypeError("network"));
    await expect(serverInvoke("get_state")).rejects.toBe("Can't reach the Kvistcode server.");
  });

  it("forgets a refused pairing and starts over", async () => {
    localStorage.setItem(TOKEN_KEY, "tok-owner-123");
    localStorage.setItem(TOKEN_SCOPE_KEY, "owner");
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ error: "Unauthorized" }), { status: 401 }));
    await expect(serverInvoke("get_state")).rejects.toBe("Unauthorized");
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(reload).toHaveBeenCalled();
  });

  it("keeps a newer pairing when an older token is refused", async () => {
    localStorage.setItem(TOKEN_KEY, "a-newer-token");
    fetchMock.mockResolvedValue(new Response("", { status: 401 }));
    await expect(serverInvoke("get_state")).rejects.toBe("Request failed (401)");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("a-newer-token");
  });
});

describe("SseParser", () => {
  it("joins data lines, skips heartbeats and handles chunks split anywhere", () => {
    const out: string[] = [];
    const p = new SseParser((d) => out.push(d));
    p.push(': heartbeat\n\ndata: {"a"');
    p.push(":1}\r\n\r\ndata: x\ndata: y\n");
    expect(out).toEqual(['{"a":1}']);
    p.push("\n");
    expect(out).toEqual(['{"a":1}', "x\ny"]);
  });
});

describe("handleMessage", () => {
  it("delivers events and turns a resync message into a resync", () => {
    const delivered: unknown[] = [];
    const resyncs = vi.fn();
    const off = onServerResync(resyncs);
    handleMessage('{"type":"agent_status","agentId":"a"}', (e) => delivered.push(e));
    handleMessage('{"type":"resync"}', (e) => delivered.push(e));
    handleMessage("not json", (e) => delivered.push(e));
    expect(delivered).toEqual([{ type: "agent_status", agentId: "a" }]);
    expect(resyncs).toHaveBeenCalledTimes(1);
    off();
    handleMessage('{"type":"resync"}', () => {});
    expect(resyncs).toHaveBeenCalledTimes(1);
  });
});

describe("serverEvents", () => {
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

  it("follows the stream with the bearer token and asks for a resync after a reconnect", async () => {
    vi.useFakeTimers();
    try {
      const events: unknown[] = [];
      const resyncs = vi.fn();
      const off = onServerResync(resyncs);
      fetchMock
        .mockResolvedValueOnce(stream(['data: {"type":"a"}\n\n']))
        .mockResolvedValueOnce(stream(['data: [{"type":"b"}]\n\n'], true));
      const stop = serverEvents((e) => events.push(e));
      await vi.advanceTimersByTimeAsync(0);
      expect(events).toEqual([{ type: "a" }]);
      expect(resyncs).not.toHaveBeenCalled();
      const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
      expect(url).toBe("/api/events?ui=desktop");
      expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok-owner-123");
      expect(init.credentials).toBe("omit");
      // The first stream ended: reconnect after a backoff, then resync.
      await vi.advanceTimersByTimeAsync(1100);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(resyncs).toHaveBeenCalledTimes(1);
      expect(events).toEqual([{ type: "a" }, [{ type: "b" }]]);
      stop();
      off();
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops for good when the token is refused", async () => {
    fetchMock.mockResolvedValue(new Response("", { status: 401 }));
    localStorage.setItem(TOKEN_KEY, "tok-owner-123");
    serverEvents(() => {});
    await vi.waitFor(() => expect(reload).toHaveBeenCalled());
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
  });
});
