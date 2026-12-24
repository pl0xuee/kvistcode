import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type Backend } from "./api";

// Screenshots stay out of the conversation's own request (tens of MB for a long one, which timed out on a
// slow connection): items name their picture files, and each is loaded once when it is shown.
beforeEach(() => {
  vi.stubGlobal("location", { hash: "", search: "?mock=0", pathname: "/", href: "http://x/?mock=0", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null });
  vi.stubGlobal("history", { replaceState() {}, pushState() {} });
  vi.stubGlobal("navigator", { onLine: true, userAgent: "" }); // Node has no onLine: the live stream would never start
  vi.resetModules();
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

describe("stored pictures", { timeout: 20_000 }, () => {
  it("asks for file names with every page of a conversation", async () => {
    const paths: string[] = [];
    const b = { kind: "http", request: (_m: string, path: string) => (paths.push(path), Promise.resolve([])) } as unknown as Backend;
    await api.items(b, "a1", 200, 900);
    await api.items(b, "a1");
    expect(paths).toEqual(["/api/agents/a1/items?pictures=files&limit=200&beforeSeq=900", "/api/agents/a1/items?pictures=files"]);
  });

  it("loads a picture once, and again after a failure", async () => {
    localStorage.setItem("armada.token", "tok-mine");
    localStorage.setItem("armada.tokenScope", "owner");
    const urls: string[] = [];
    let fail = true;
    vi.stubGlobal("fetch", (input: string) => {
      const u = new URL(input, "http://x");
      const json = (body: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }));
      if (u.pathname === "/api/session") return json({ scope: "owner", agentId: null, version: "1.1.12", level: "phone" });
      if (u.pathname === "/api/state") return json({ agents: [], accounts: [] });
      if (u.pathname === "/api/events") {
        urls.push(u.pathname + u.search);
        return new Promise<Response>(() => {});
      }
      if (u.pathname.startsWith("/api/pictures/")) {
        urls.push(u.pathname);
        return fail ? json({ error: "gone" }, 404) : json({ name: "shot.png", mimeType: "image/png", data: "AAAA" });
      }
      return json({ error: "Not found" }, 404);
    });
    const { boot, fetchPicture } = await import("./controller");
    await boot();
    await expect(fetchPicture("ab.png")).rejects.toThrow();
    fail = false;
    const [one, two] = await Promise.all([fetchPicture("ab.png"), fetchPicture("ab.png")]);
    expect(one.data).toBe("AAAA");
    expect(two).toBe(one);
    expect(await fetchPicture("ab.png")).toBe(one);
    expect(urls.filter((p) => p === "/api/pictures/ab.png")).toHaveLength(2); // the failed one, then one shared
    await vi.waitFor(() => expect(urls).toContain("/api/events?pictures=files"), 5000);
  });
});
