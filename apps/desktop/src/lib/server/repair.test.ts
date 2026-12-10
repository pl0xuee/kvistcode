import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { capabilityOn, fullAccessStateOn } from "../capabilities";
import { TOKEN_KEY, TOKEN_SCOPE_KEY } from "./auth";
import { forgetThisBrowser, unpairAllAndPairAgain, type BrowserRemoteStatus } from "./repair";
import { configureServer, NEEDS_FULL, serverInvoke } from "./transport";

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

const status = (repairCode?: string): BrowserRemoteStatus =>
  ({ enabled: true, devices: [], currentDeviceId: null, repairCode }) as unknown as BrowserRemoteStatus;

beforeEach(() => {
  vi.stubGlobal("localStorage", memoryStorage());
  vi.stubGlobal("sessionStorage", memoryStorage());
  vi.stubGlobal("location", { reload, origin: "http://server:8080", pathname: "/desktop/", search: "", hash: "" });
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  reload.mockReset();
  localStorage.setItem(TOKEN_KEY, "tok-old-123");
  localStorage.setItem(TOKEN_SCOPE_KEY, "owner");
  configureServer({
    token: "tok-old-123",
    level: "full",
    commands: { remote_rotate_token: "full", get_state: "phone" },
  });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("unpairAllAndPairAgain", () => {
  it("pairs this browser again with the code the server hands back", async () => {
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ token: "tok-new-456", scope: "owner" })));
    const out = await unpairAllAndPairAgain(async () => status("123-456"));
    expect(out).toBe("paired-again");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("tok-new-456");
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe("/api/pair");
    expect(JSON.parse(init.body).code).toBe("123-456");
  });

  it("signs out (forgets the old token) when there is no code or pairing fails", async () => {
    expect(await unpairAllAndPairAgain(async () => status())).toBe("signed-out");
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();

    localStorage.setItem(TOKEN_KEY, "tok-old-123");
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ error: "That code expired" }), { status: 410 }));
    expect(await unpairAllAndPairAgain(async () => status("123-456"))).toBe("signed-out");
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
  });

  it("doesn't reload to the pairing screen while the old token gets refused", async () => {
    const out = await unpairAllAndPairAgain(async () => {
      // A call racing the rotate: the server already refuses the old token.
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ error: "unpaired" }), { status: 401 }));
      await expect(serverInvoke("get_state")).rejects.toBe("unpaired");
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ token: "tok-new-456", scope: "owner" })));
      return status("123-456");
    });
    expect(out).toBe("paired-again");
    expect(reload).not.toHaveBeenCalled();
    expect(localStorage.getItem(TOKEN_KEY)).toBe("tok-new-456");
  });

  it("a refused token outside of it still sends the page to the pairing screen", async () => {
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ error: "unpaired" }), { status: 401 }));
    await expect(serverInvoke("get_state")).rejects.toBe("unpaired");
    expect(reload).toHaveBeenCalledOnce();
  });
});

describe("forgetThisBrowser", () => {
  it("forgets only the current pairing", () => {
    forgetThisBrowser();
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
    localStorage.setItem(TOKEN_KEY, "tok-newer-789");
    forgetThisBrowser();
    expect(localStorage.getItem(TOKEN_KEY)).toBe("tok-newer-789");
  });
});

describe("settings only full access changes", () => {
  it("are open everywhere but a phone-level browser on the server", () => {
    expect(fullAccessStateOn("tauri").available).toBe(true);
    expect(fullAccessStateOn("mock").available).toBe(true);
    expect(fullAccessStateOn("server").available).toBe(true);
    configureServer({ token: "t", level: "phone", commands: {} });
    expect(fullAccessStateOn("tauri").available).toBe(true);
    expect(fullAccessStateOn("server")).toEqual({ available: false, reason: NEEDS_FULL });
  });

  it("desktop-shell and start-flag settings are greyed out on the server only, with a reason", () => {
    for (const name of ["desktopShell", "remoteAccessSettings"] as const) {
      expect(capabilityOn("tauri", name).available).toBe(true);
      const c = capabilityOn("server", name);
      expect(c.available).toBe(false);
      if (!c.available) expect(c.reason).toMatch(/server/);
    }
  });
});
