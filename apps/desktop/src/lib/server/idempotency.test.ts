import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IN_FLIGHT, needsKey, newKey, sendOnce, withKey } from "./idempotency";
import { configureServer, serverInvoke } from "./transport";

const noWait = () => Promise.resolve();
const ok = (body: unknown) => new Response(JSON.stringify(body), { status: 200 });
const inFlight = () => new Response(JSON.stringify({ error: IN_FLIGHT }), { status: 409 });

describe("idempotency keys", () => {
  it("are fresh for each call of a command that must run once, and absent for others", () => {
    const a = withKey("create_agent", { req: {} });
    const b = withKey("create_agent", { req: {} });
    expect(a.idempotencyKey).toMatch(/^[0-9a-f]{32}$/);
    expect(a.idempotencyKey).not.toBe(b.idempotencyKey);
    expect(withKey("send_prompt", { agentId: "a" }).idempotencyKey).toBeTypeOf("string");
    expect(withKey("get_state", {})).toEqual({});
    expect(needsKey("rename_agent")).toBe(false);
    expect(newKey()).toHaveLength(32);
  });
});

describe("sendOnce", () => {
  it("retries a network failure with the same request, then gives up", async () => {
    const send = vi
      .fn()
      .mockRejectedValueOnce(new TypeError("dropped"))
      .mockResolvedValueOnce(ok({ id: "a1" }));
    const res = await sendOnce(send, noWait);
    expect(await res.json()).toEqual({ id: "a1" });
    expect(send).toHaveBeenCalledTimes(2);

    const down = vi.fn().mockRejectedValue(new TypeError("down"));
    await expect(sendOnce(down, noWait)).rejects.toThrow("down");
    expect(down).toHaveBeenCalledTimes(4);
  });

  it("waits while the server says the first request still runs", async () => {
    const send = vi.fn().mockResolvedValueOnce(inFlight()).mockResolvedValueOnce(inFlight()).mockResolvedValue(ok(1));
    const res = await sendOnce(send, noWait);
    expect(res.status).toBe(200);
    expect(send).toHaveBeenCalledTimes(3);
  });

  it("answers any other conflict as is", async () => {
    const other = new Response(JSON.stringify({ error: "The agent isn't running anymore" }), { status: 409 });
    const send = vi.fn().mockResolvedValue(other);
    expect((await sendOnce(send, noWait)).status).toBe(409);
    expect(send).toHaveBeenCalledTimes(1);
  });
});

describe("serverInvoke with a key", () => {
  let fetchMock: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    configureServer({ token: "t", level: "phone", commands: { create_agent: "phone", get_state: "phone" } });
  });
  afterEach(() => {
    configureServer(null);
    vi.unstubAllGlobals();
  });

  it("sends the same key again after a dropped connection", async () => {
    fetchMock.mockRejectedValueOnce(new TypeError("dropped")).mockResolvedValueOnce(ok({ id: "a1" }));
    vi.useFakeTimers();
    try {
      const done = serverInvoke("create_agent", { req: { prompt: "hi" } });
      await vi.runAllTimersAsync();
      await expect(done).resolves.toEqual({ id: "a1" });
    } finally {
      vi.useRealTimers();
    }
    const bodies = fetchMock.mock.calls.map(([, init]) => JSON.parse((init as RequestInit).body as string));
    expect(bodies).toHaveLength(2);
    expect(bodies[0].idempotencyKey).toBeTypeOf("string");
    expect(bodies[1]).toEqual(bodies[0]);
  });

  it("doesn't retry a command that may run twice", async () => {
    fetchMock.mockRejectedValue(new TypeError("dropped"));
    await expect(serverInvoke("get_state")).rejects.toBe("Can't reach the Kvistcode server.");
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});
