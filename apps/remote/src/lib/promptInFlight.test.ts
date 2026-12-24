import { afterEach, beforeEach, expect, it, vi } from "vitest";

// The bubble of a message being sent is in memory only: its text must be on the device until it got through.
beforeEach(() => {
  vi.stubGlobal("location", { hash: "#/agent/a1", search: "?mock=0", pathname: "/", href: "http://x/?mock=0#/agent/a1", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null });
  vi.stubGlobal("history", { state: null, replaceState() {}, pushState() {} });
  vi.resetModules();
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
const user = (seq: number, text: string) => ({ id: `u${seq}`, agentId: "a1", seq, ts: seq, kind: "user_message", text });
const stored = () => localStorage.getItem("kvistcode.unsent.a1");

async function connected() {
  let reply!: (r: Response) => void;
  const server = { items: [user(3, "earlier")], reply: () => reply(json({})) };
  vi.stubGlobal("fetch", (input: string, init?: RequestInit) => {
    const path = new URL(input, "http://x").pathname;
    if (init?.method === "POST" && path === "/api/agents/a1/prompt") return new Promise<Response>((r) => (reply = r));
    if (path.startsWith("/api/events")) return new Promise<Response>(() => {});
    if (path === "/api/session") return Promise.resolve(json({ scope: "owner", agentId: null, version: "1.1.9", level: "phone" }));
    if (path === "/api/state")
      return Promise.resolve(json({ agents: [{ id: "a1", title: "A", status: "idle", provider: "claude", accountId: "acc", projectPath: "/p", queue: [], pendingPermissions: 0 }], accounts: [] }));
    return Promise.resolve(json(path === "/api/agents/a1/items" ? server.items : []));
  });
  localStorage.setItem("armada.token", "tok");
  localStorage.setItem("armada.tokenScope", "owner");
  const controller = await import("./controller");
  await controller.boot();
  await controller.refreshState();
  await controller.loadTimeline("a1");
  return { server, controller };
}

it("keeps the text while the message is out, and forgets it when it was taken", async () => {
  const { server, controller } = await connected();
  const sent = controller.sendPrompt("a1", "on its way");
  expect(JSON.parse(stored()!)).toMatchObject([{ text: "on its way", afterSeq: 3 }]);
  server.reply();
  expect(await sent).toBe(true);
  expect(stored()).toBeNull();
});

it("forgets it once it shows in the conversation, before the reply", async () => {
  const { server, controller } = await connected();
  const sent = controller.sendPrompt("a1", "on its way");
  server.items = [user(3, "earlier"), user(4, "on its way")];
  await controller.loadTimeline("a1");
  expect(stored()).toBeNull();
  server.reply();
  await sent;
});
