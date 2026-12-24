import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// "Unpair this device" tells the server first, so the token stops working there too; offline it still forgets.
beforeEach(() => {
  vi.stubGlobal("location", { hash: "", search: "?mock=0", pathname: "/", href: "http://x/?mock=0", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null });
  vi.stubGlobal("history", { replaceState() {}, pushState() {} });
  vi.resetModules();
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

type Call = { method: string; path: string; auth: string | null };

/** A server that knows this device: answers the session and state, never ends the event stream. */
function server(calls: Call[], unpair: () => Promise<Response>) {
  return (input: string, init: RequestInit = {}) => {
    const path = new URL(input, "http://x").pathname;
    const method = init.method ?? "GET";
    calls.push({ method, path, auth: new Headers(init.headers).get("Authorization") });
    const json = (body: unknown) => Promise.resolve(new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } }));
    if (path === "/api/session/unpair") return unpair();
    if (path === "/api/session") return json({ scope: "owner", agentId: null, version: "1.1.5", level: "phone" });
    if (path === "/api/state") return json({ agents: [], accounts: [] });
    if (path.startsWith("/api/events")) return new Promise<Response>(() => {});
    return Promise.resolve(new Response(JSON.stringify({ error: "Not found" }), { status: 404 }));
  };
}

async function paired(calls: Call[], unpair: () => Promise<Response>) {
  localStorage.setItem("armada.token", "tok-mine");
  localStorage.setItem("armada.tokenScope", "owner");
  localStorage.setItem("armada.draft.a1", "half a secret");
  vi.stubGlobal("fetch", server(calls, unpair));
  const controller = await import("./controller");
  const { getState } = await import("./store");
  await controller.boot();
  expect(getState().phase).toBe("ready");
  return { unpair: controller.unpair, getState };
}

// Loading the controller is slow on a busy machine (the whole suite runs in parallel).
describe("unpairing this device", { timeout: 20_000 }, () => {
  it("signs its own token out on the server, then forgets the pairing", async () => {
    const calls: Call[] = [];
    const { unpair, getState } = await paired(calls, () => Promise.resolve(new Response('{"ok":true}', { status: 200 })));
    await unpair();
    const signOut = calls.filter((c) => c.path === "/api/session/unpair");
    expect(signOut).toEqual([{ method: "POST", path: "/api/session/unpair", auth: "Bearer tok-mine" }]);
    expect(getState().phase).toBe("unpaired");
    // Asked by hand: not shown as "revoked".
    expect(getState().unpairedReason).toBeNull();
    expect(localStorage.getItem("armada.token")).toBeNull();
    expect(localStorage.getItem("armada.draft.a1")).toBeNull();
    expect(getState().busy.unpair).toBeUndefined();
  });

  it("still forgets the pairing when the server can't be reached", async () => {
    const calls: Call[] = [];
    const { unpair, getState } = await paired(calls, () => Promise.reject(new TypeError("Failed to fetch")));
    await unpair();
    expect(calls.some((c) => c.path === "/api/session/unpair")).toBe(true);
    expect(getState().phase).toBe("unpaired");
    expect(localStorage.getItem("armada.token")).toBeNull();
  });

  it("doesn't wait for the server while offline", async () => {
    const calls: Call[] = [];
    const { unpair, getState } = await paired(calls, () => Promise.resolve(new Response("{}", { status: 200 })));
    vi.stubGlobal("navigator", { ...navigator, onLine: false });
    await unpair();
    expect(calls.some((c) => c.path === "/api/session/unpair")).toBe(false);
    expect(getState().phase).toBe("unpaired");
  });
});
