import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// After a lost stream the phone refetches the state and the open conversation. A turn that ended meanwhile
// must not show as over ("Idle", no "Working…" line) above a reply that hasn't come in yet: both land together.
beforeEach(() => {
  vi.stubGlobal("location", { hash: "#/agent/a1", search: "?mock=0", pathname: "/", href: "http://x/?mock=0#/agent/a1", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null });
  vi.stubGlobal("history", { state: null, replaceState() {}, pushState() {} });
  vi.resetModules();
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

const agent = (status: string) => ({ id: "a1", title: "A", status, provider: "claude", accountId: "acc", projectPath: "/p", queue: [], pendingPermissions: 0, unread: false });
const user = { id: "u1", agentId: "a1", seq: 1, ts: 1, kind: "user_message", text: "hi" };
const reply = { id: "m1", agentId: "a1", seq: 2, ts: 2, kind: "agent_message", text: "Done." };

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}
const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
const tick = () => new Promise((r) => setTimeout(r, 0));

describe("resync after a lost stream", { timeout: 20_000 }, () => {
  it("applies the agent's new status and the conversation's new items in one go", async () => {
    let status = "working";
    let items: unknown[] = [user];
    let held: ReturnType<typeof deferred<Response>> | null = null;
    vi.stubGlobal("fetch", (input: string) => {
      const path = new URL(input, "http://x").pathname;
      if (path === "/api/session") return Promise.resolve(json({ scope: "owner", agentId: null, version: "1.1.8", level: "phone" }));
      if (path === "/api/state") return Promise.resolve(json({ agents: [agent(status)], accounts: [] }));
      if (path === "/api/agents/a1/items") return held ? held.promise : Promise.resolve(json(items));
      if (path.startsWith("/api/events")) return new Promise<Response>(() => {});
      return Promise.resolve(json([]));
    });
    localStorage.setItem("armada.token", "tok");
    localStorage.setItem("armada.tokenScope", "owner");
    const controller = await import("./controller");
    const { getState } = await import("./store");
    await controller.boot();
    await controller.refreshState();
    await controller.loadTimeline("a1");
    expect(getState().agents.a1.status).toBe("working");
    expect(getState().timelines.a1.items.map((i) => i.id)).toEqual(["u1"]);

    // The turn ends while the stream is down; the conversation's refetch is the slow one.
    status = "idle";
    items = [user, reply];
    held = deferred<Response>();
    const done = controller.resync();
    const seen: string[] = [];
    for (let i = 0; i < 5; i++) {
      await tick();
      seen.push(`${getState().agents.a1.status}/${getState().timelines.a1.items.length}`);
    }
    // The state is in, but held back until the items are: never "idle" over the old conversation.
    expect(seen.every((s) => s === "working/1")).toBe(true);
    held.resolve(json(items));
    await done;
    await tick();
    expect(getState().agents.a1.status).toBe("idle");
    expect(getState().timelines.a1.items.map((i) => i.id)).toEqual(["u1", "m1"]);
    expect(getState().timelines.a1.stale).toBe(false);
  });

  it("still applies the state when the conversation can't be fetched", async () => {
    let status = "working";
    let fail = false;
    vi.stubGlobal("fetch", (input: string) => {
      const path = new URL(input, "http://x").pathname;
      if (path === "/api/session") return Promise.resolve(json({ scope: "owner", agentId: null, version: "1.1.8", level: "phone" }));
      if (path === "/api/state") return Promise.resolve(json({ agents: [agent(status)], accounts: [] }));
      if (path === "/api/agents/a1/items") return fail ? Promise.reject(new TypeError("Failed to fetch")) : Promise.resolve(json([user]));
      if (path.startsWith("/api/events")) return new Promise<Response>(() => {});
      return Promise.resolve(json([]));
    });
    localStorage.setItem("armada.token", "tok");
    localStorage.setItem("armada.tokenScope", "owner");
    const controller = await import("./controller");
    const { getState } = await import("./store");
    await controller.boot();
    await controller.refreshState();
    await controller.loadTimeline("a1");
    status = "idle";
    fail = true;
    await controller.resync();
    await tick();
    expect(getState().agents.a1.status).toBe("idle");
    // Kept, marked for another try.
    expect(getState().timelines.a1.items.map((i) => i.id)).toEqual(["u1"]);
    expect(getState().timelines.a1.stale).toBe(true);
  });

  it("doesn't hold the state back for long when the conversation is slow to come", async () => {
    let status = "working";
    let hang = false;
    vi.stubGlobal("fetch", (input: string) => {
      const path = new URL(input, "http://x").pathname;
      if (path === "/api/session") return Promise.resolve(json({ scope: "owner", agentId: null, version: "1.1.8", level: "phone" }));
      if (path === "/api/state") return Promise.resolve(json({ agents: [agent(status)], accounts: [] }));
      if (path === "/api/agents/a1/items") return hang ? new Promise<Response>(() => {}) : Promise.resolve(json([user]));
      if (path.startsWith("/api/events")) return new Promise<Response>(() => {});
      return Promise.resolve(json([]));
    });
    localStorage.setItem("armada.token", "tok");
    localStorage.setItem("armada.tokenScope", "owner");
    const controller = await import("./controller");
    const { getState } = await import("./store");
    await controller.boot();
    await controller.refreshState();
    await controller.loadTimeline("a1");
    status = "idle";
    hang = true;
    const started = Date.now();
    await controller.resync();
    expect(getState().agents.a1.status).toBe("idle");
    expect(Date.now() - started).toBeLessThan(6_000);
  });
});
