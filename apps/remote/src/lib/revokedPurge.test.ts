import { beforeEach, describe, expect, it, vi } from "vitest";

// A pairing the desktop revoked leaves nothing behind, the same as unpairing by hand.
beforeEach(() => {
  vi.stubGlobal("location", { hash: "", search: "?mock=0", pathname: "/", href: "http://x/?mock=0", origin: "http://x", assign() {}, replace() {} });
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("document", { addEventListener() {}, removeEventListener() {}, visibilityState: "visible", querySelector: () => null });
  vi.stubGlobal("history", { replaceState() {}, pushState() {} });
  vi.resetModules();
  localStorage.clear();
});

describe("a rejected stored pairing", () => {
  it("forgets drafts, remembered projects and the host kind", async () => {
    localStorage.setItem("armada.token", "tok-old");
    localStorage.setItem("armada.tokenScope", "owner");
    localStorage.setItem("armada.draft.a1", "half a secret");
    localStorage.setItem("armada.newAgent.last", '{"projectPath":"/work/secret"}');
    localStorage.setItem("armada.fleet.collapsed", '["/work/secret"]');
    localStorage.setItem("kvistcode.web.foldedProjects", '["/work/secret"]');
    localStorage.setItem("armada.headless", "1");
    localStorage.setItem("armada.tip.install", "1");
    vi.stubGlobal("fetch", () => Promise.resolve(new Response(JSON.stringify({ error: "unauthorized" }), { status: 401 })));
    const { boot } = await import("./controller");
    const { getState } = await import("./store");
    await boot();
    expect(getState().phase).toBe("unpaired");
    expect(getState().unpairedReason).toBe("revoked");
    const left = Array.from({ length: localStorage.length }, (_, i) => localStorage.key(i));
    expect(left).toEqual(["armada.tip.install"]);
    vi.unstubAllGlobals();
  });
});
