// api.ts picks its transport from the host: Tauri IPC in the app, HTTP when served by kvistcode-server.
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => "from-tauri"),
  Channel: class {},
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.resetModules();
});

describe("api transport", () => {
  it("calls Tauri's invoke in the desktop app", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    const core = await import("@tauri-apps/api/core");
    const { api } = await import("./api");
    await expect(api.getState()).resolves.toBe("from-tauri");
    expect(core.invoke).toHaveBeenCalledWith("get_state", undefined);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("posts to the server when built for it, and never touches Tauri", async () => {
    vi.stubEnv("VITE_KVISTCODE_HOST", "server");
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(null), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const core = await import("@tauri-apps/api/core");
    vi.mocked(core.invoke).mockClear();
    const { configureServer } = await import("./server/transport");
    configureServer({ token: "tok-owner-123", level: "phone", commands: { send_prompt: "phone" } });
    const { api } = await import("./api");
    await api.sendPrompt("agent-1", "hello");
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/invoke/send_prompt");
    expect(JSON.parse(init.body as string)).toMatchObject({ agentId: "agent-1", text: "hello" });
    await expect(api.getState()).rejects.toBe("Not available in the web app yet");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(core.invoke).not.toHaveBeenCalled();
  });
});
