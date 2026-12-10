import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { configureServer, handleMessage, serverInvokeWithChannel } from "./transport";

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.useFakeTimers();
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  configureServer({ token: "tok", level: "phone", commands: { pull_local_model: "phone" } });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** The channel id the last call sent in `key`. */
function sentChannel(key: string): string {
  const [, init] = fetchMock.mock.calls.at(-1) as [string, RequestInit];
  return (JSON.parse(init.body as string) as Record<string, string>)[key];
}

describe("channel-style commands over the server", () => {
  it("sends a fresh channel id in the argument and delivers that channel's messages", async () => {
    let finish!: (r: Response) => void;
    fetchMock.mockReturnValue(new Promise<Response>((r) => (finish = r)));
    const got: unknown[] = [];
    const done = serverInvokeWithChannel<void, { status: string }>(
      "pull_local_model",
      { baseUrl: "http://127.0.0.1:11434", model: "m", pullId: "p1" },
      "onProgress",
      (m) => got.push(m),
    );
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
    const id = sentChannel("onProgress");
    expect(id).toMatch(/^ch-[0-9a-f]{24}$/);
    const [, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(JSON.parse(init.body as string)).toMatchObject({ pullId: "p1", model: "m" });

    const deliver = vi.fn();
    handleMessage(JSON.stringify({ type: "channel", id, message: { status: "pulling" } }), deliver);
    handleMessage(JSON.stringify({ type: "channel", id: "ch-someone-else", message: { status: "x" } }), deliver);
    expect(got).toEqual([{ status: "pulling" }]);
    expect(deliver).not.toHaveBeenCalled();

    finish(new Response("null", { status: 200 }));
    await expect(done).resolves.toBeNull();
    // Messages still on the way right after the answer arrive; later ones don't.
    handleMessage(JSON.stringify({ type: "channel", id, message: { status: "success" } }), deliver);
    vi.advanceTimersByTime(5000);
    handleMessage(JSON.stringify({ type: "channel", id, message: { status: "late" } }), deliver);
    expect(got).toEqual([{ status: "pulling" }, { status: "success" }]);
  });

  it("rejects like serverInvoke and stops listening", async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ error: "That download is already running" }), { status: 409 }));
    const got: unknown[] = [];
    await expect(serverInvokeWithChannel("pull_local_model", {}, "onProgress", (m) => got.push(m))).rejects.toBe(
      "That download is already running",
    );
    const id = sentChannel("onProgress");
    vi.advanceTimersByTime(5000);
    handleMessage(JSON.stringify({ type: "channel", id, message: 1 }), () => {});
    expect(got).toEqual([]);
  });
});
