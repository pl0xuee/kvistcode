import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// A refresh that fails while the stream stays healthy: nothing else would ask again, so the phone does.
const page = { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null };
beforeEach(() => {
  page.visibilityState = "visible";
  vi.stubGlobal("location", { hash: "", search: "?mock=0", pathname: "/", href: "http://x/?mock=0", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", page);
  vi.stubGlobal("navigator", { onLine: true, userAgent: "test" });
  vi.stubGlobal("history", { state: null, replaceState() {}, pushState() {} });
  vi.resetModules();
  vi.useFakeTimers();
  localStorage.clear();
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });

async function connected() {
  const server = { down: false, title: "Old", asked: [] as string[] };
  vi.stubGlobal("fetch", async (input: string) => {
    const path = new URL(input, "http://x").pathname;
    if (path === "/api/session") return json({ scope: "owner", agentId: null, version: "1.1.9", level: "phone" });
    // An open stream that says something now and then, as the real one does.
    if (path.startsWith("/api/events"))
      return new Response(new ReadableStream({ start: (c) => void setInterval(() => c.enqueue(new TextEncoder().encode(": ping\n\n")), 5_000) }), { status: 200 });
    if (path === "/api/state" || path === "/api/permissions") {
      server.asked.push(path);
      if (server.down) throw new TypeError("Failed to fetch");
    }
    if (path === "/api/state")
      return json({ agents: [{ id: "a1", title: server.title, status: "idle", provider: "claude", accountId: "acc", projectPath: "/p", queue: [], pendingPermissions: 0 }], accounts: [] });
    return json([]);
  });
  localStorage.setItem("armada.token", "tok");
  localStorage.setItem("armada.tokenScope", "owner");
  const controller = await import("./controller");
  const { getState } = await import("./store");
  await controller.boot();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(getState().stateStatus).toBe("ready");
  expect(getState().permissionsStatus).toBe("ready");
  server.asked = [];
  return { server, controller, getState };
}

describe("a refresh that fails with older data on screen", { timeout: 20_000 }, () => {
  it("is tried again, less and less often, until it works", async () => {
    const { server, controller, getState } = await connected();
    server.down = true;
    server.title = "New";
    void controller.refreshState();
    void controller.loadPermissions();
    await vi.advanceTimersByTimeAsync(60_000);
    const tries = server.asked.filter((p) => p === "/api/state").length;
    expect(tries).toBeGreaterThan(3);
    expect(tries).toBeLessThan(8);
    expect(server.asked.filter((p) => p === "/api/permissions").length).toBe(tries);
    expect(getState().agents.a1.title).toBe("Old");
    server.down = false;
    await vi.advanceTimersByTimeAsync(31_000);
    expect(getState().agents.a1.title).toBe("New");
    // And then it is left alone.
    server.asked = [];
    await vi.advanceTimersByTimeAsync(120_000);
    expect(server.asked).toEqual([]);
  });

  it("is not tried while the page is hidden", async () => {
    const { server, controller } = await connected();
    server.down = true;
    void controller.refreshState();
    await vi.advanceTimersByTimeAsync(100);
    page.visibilityState = "hidden";
    server.asked = [];
    await vi.advanceTimersByTimeAsync(120_000);
    expect(server.asked).toEqual([]);
  });

  it("is dropped when this device is unpaired", async () => {
    const { server, controller } = await connected();
    server.down = true;
    void controller.refreshState();
    void controller.loadPermissions();
    await vi.advanceTimersByTimeAsync(100);
    server.asked = [];
    void controller.unpair();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(server.asked).toEqual([]);
  });
});
