import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { adoptValidatedToken, parsePasted, SHARED_TOKEN_KEY, TOKEN_KEY, TOKEN_SCOPE_KEY } from "./auth";
import { connect, openServerSession, submitPasted } from "./gate";
import { canInvoke, configureServer, serverConfig } from "./transport";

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

const CODE = "0123456789abcdef0123456789abcdef";
const replaceState = vi.fn();
let fetchMock: ReturnType<typeof vi.fn>;
let loc: { origin: string; pathname: string; search: string; hash: string };

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });

/** A tiny kvistcode-server: one owner token, one viewer token, one pairing code. */
function fakeServer(opts: { level?: "phone" | "full" } = {}) {
  fetchMock.mockImplementation(async (url: string, init?: RequestInit) => {
    const auth = (init?.headers as Record<string, string> | undefined)?.Authorization;
    if (url === "/api/pair") {
      const body = JSON.parse(String(init?.body)) as { code: string; deviceName: string };
      return body.code === CODE
        ? json({ token: "owner-token-1", scope: "owner" })
        : json({ error: "Unknown code" }, 401);
    }
    const token = auth?.replace(/^Bearer /, "");
    if (token !== "owner-token-1" && token !== "viewer-token-1") return json({ error: "Unauthorized" }, 401);
    if (url === "/api/session")
      return json({
        scope: token === "owner-token-1" ? "owner" : "viewer",
        agentId: null,
        version: "1.1.0",
        headless: true,
        level: opts.level ?? "phone",
      });
    if (url === "/api/invoke")
      return json({ level: opts.level ?? "phone", commands: { get_state: "phone", create_agent: "full" } });
    return json({ error: "Not found" }, 404);
  });
}

beforeEach(() => {
  vi.stubGlobal("localStorage", memoryStorage());
  vi.stubGlobal("sessionStorage", memoryStorage());
  loc = { origin: "http://server:8080", pathname: "/desktop/", search: "", hash: "" };
  vi.stubGlobal("location", loc);
  vi.stubGlobal("history", { replaceState });
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (X11; Linux x86_64) Chrome/130.0" });
  replaceState.mockReset();
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  configureServer(null);
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("openServerSession", () => {
  it("asks to pair a browser that isn't paired", async () => {
    fakeServer();
    await expect(openServerSession()).resolves.toEqual({ kind: "pair", error: null });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("pairs from a #pair= link, scrubs it from the address and loads the command list", async () => {
    fakeServer();
    loc.hash = `#pair=${CODE}`;
    const s = await openServerSession();
    expect(s.kind).toBe("ready");
    expect(replaceState).toHaveBeenCalledWith(null, "", "/desktop/");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("owner-token-1");
    expect(localStorage.getItem(TOKEN_SCOPE_KEY)).toBe("owner");
    const pair = fetchMock.mock.calls.find(([u]) => u === "/api/pair") as [string, RequestInit];
    expect(JSON.parse(String(pair[1].body))).toEqual({ code: CODE, deviceName: "Chrome on Linux (desktop view)" });
    expect(serverConfig()?.token).toBe("owner-token-1");
    expect(canInvoke("get_state")).toBe(true);
    expect(canInvoke("create_agent")).toBe(false);
  });

  it("reuses this browser's pairing", async () => {
    fakeServer({ level: "full" });
    localStorage.setItem(TOKEN_KEY, "owner-token-1");
    localStorage.setItem(TOKEN_SCOPE_KEY, "owner");
    const s = await openServerSession();
    expect(s).toMatchObject({ kind: "ready", session: { scope: "owner", level: "full" } });
    expect(canInvoke("create_agent")).toBe(true);
  });

  it("forgets a revoked pairing and asks to pair again", async () => {
    fakeServer();
    localStorage.setItem(TOKEN_KEY, "revoked-token-9");
    await expect(openServerSession()).resolves.toEqual({ kind: "pair", error: null });
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(serverConfig()).toBeNull();
  });

  it("refuses a read-only link and stores nothing", async () => {
    fakeServer();
    loc.hash = "#token=viewer-token-1";
    await expect(openServerSession()).resolves.toEqual({ kind: "viewer" });
    expect(localStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(serverConfig()).toBeNull();
  });

  it("says when the server can't be reached, and keeps the pairing", async () => {
    fetchMock.mockRejectedValue(new TypeError("Failed to fetch"));
    localStorage.setItem(TOKEN_KEY, "owner-token-1");
    const s = await openServerSession();
    expect(s.kind).toBe("offline");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("owner-token-1");
  });
});

describe("submitPasted", () => {
  it("pairs with a pasted link from this server or a bare code", async () => {
    fakeServer();
    await expect(submitPasted(`http://server:8080/#pair=${CODE}`)).resolves.toMatchObject({ kind: "ready" });
    localStorage.clear();
    await expect(submitPasted(CODE)).resolves.toMatchObject({ kind: "ready" });
  });

  it("refuses a link to another server, junk, and a used code", async () => {
    fakeServer();
    await expect(submitPasted(`http://elsewhere:8080/#pair=${CODE}`)).resolves.toMatchObject({ kind: "pair" });
    expect(fetchMock).not.toHaveBeenCalled();
    await expect(submitPasted("hello there")).resolves.toMatchObject({ kind: "pair" });
    const used = await submitPasted("ffffffffffffffffffffffffffffffff");
    expect(used.kind).toBe("pair");
    if (used.kind === "pair") expect(used.error).toMatch(/expired/);
  });

  it("does not forget a stored pairing because a pasted token was refused", async () => {
    fakeServer();
    localStorage.setItem(TOKEN_KEY, "owner-token-1");
    const s = await connect("some-old-token-x", true);
    expect(s.kind).toBe("pair");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("owner-token-1");
  });
});

describe("auth helpers", () => {
  it("parses pasted links, codes and tokens", () => {
    expect(parsePasted(CODE)).toEqual({ kind: "pair", code: CODE });
    expect(parsePasted(`#pair=${CODE}`)).toEqual({ kind: "pair", code: CODE });
    expect(parsePasted("http://server:8080/?ui=phone#token=abcdefgh12")).toEqual({
      kind: "token",
      token: "abcdefgh12",
    });
    expect(parsePasted("   ")).toEqual({ kind: "invalid" });
  });

  it("keeps a read-only link for this tab only on a browser paired as owner", () => {
    localStorage.setItem(TOKEN_KEY, "owner-token-1");
    localStorage.setItem(TOKEN_SCOPE_KEY, "owner");
    expect(adoptValidatedToken("viewer-token-1", "viewer")).toBe("shared");
    expect(localStorage.getItem(TOKEN_KEY)).toBe("owner-token-1");
    expect(sessionStorage.getItem(SHARED_TOKEN_KEY)).toBe("viewer-token-1");
  });
});
