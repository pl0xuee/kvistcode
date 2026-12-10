// A preview served by kvistcode-server runs in an opaque origin, so the app can only post to it with "*",
// and "*" reaches whatever page the frame has been sent to. There the app must never send the session
// secret: the agent knows the app by origin instead. Also: what the pane says when it can't show the page.
import { describe, expect, it } from "vitest";
import { parentMessage, previewBlocked, previewSession } from "@/components/workspace/usePreviewPage";
import BUNDLE from "../../src-tauri/assets/preview-agent.js?raw";

const KEY = "0123456789abcdef0123456789abcdef";
const APP = "http://server:8080";
const MOUNT = "/preview/abc123";

interface Posted {
  msg: Record<string, unknown>;
  target: string;
}

/** Runs the bundle as served by the server's proxy (`mount` filled in) at `path`, with a stand-in parent. */
function load(mount: string | null, path = `${MOUNT}/`) {
  const posted: Posted[] = [];
  const handlers: Record<string, ((e: unknown) => void)[]> = {};
  const parent = {
    postMessage: (msg: Record<string, unknown>, target: string) => posted.push({ msg, target }),
  };
  const noop = () => undefined;
  const win: Record<string, any> = {
    parent,
    top: parent,
    addEventListener: (type: string, fn: (e: unknown) => void) => (handlers[type] ??= []).push(fn),
    removeEventListener: noop,
    innerWidth: 800,
    innerHeight: 600,
    history: { length: 1, back: noop, forward: noop, pushState: noop, replaceState: noop },
    sessionStorage: { getItem: () => null, setItem: noop },
    setTimeout,
    clearTimeout,
    getComputedStyle: () => ({ backgroundColor: "rgb(255, 255, 255)" }),
  };
  win.window = win;
  const el = { nodeType: 1, style: {}, appendChild: noop };
  const doc = { addEventListener: noop, documentElement: el, body: el, title: "t", createElement: () => ({ style: {} }) };
  win.document = doc;
  const quiet = { log: noop, info: noop, debug: noop, warn: noop, error: noop };
  let js = BUNDLE.replaceAll("__KVISTCODE_PREVIEW_KEY__", KEY);
  if (mount !== null) js = js.replaceAll("__KVISTCODE_PREVIEW_MOUNT__", mount);
  new Function("window", "document", "console", "location", "getComputedStyle", js)(
    win,
    doc,
    quiet,
    { href: `${APP}${path}`, origin: APP, pathname: path },
    win.getComputedStyle,
  );
  const send = (data: unknown, origin: string, source: unknown = parent) =>
    handlers.message?.forEach((fn) => fn({ data, origin, source }));
  return { posted, send };
}

const mounted = previewSession({ url: `${MOUNT}/`, token: KEY }, "http://localhost:5173", true, `${APP}/desktop/`);
const desktop = previewSession({ url: "http://127.0.0.1:50000/", token: KEY }, "http://localhost:5173", false);

describe("the app's messages to a preview", () => {
  it("carry no secret when posted with *", () => {
    expect(mounted.target).toBe("*");
    for (const cmd of ["init", "ping", "screenshot", "inspect", "history"]) {
      const m = parentMessage(mounted, { cmd });
      expect(m).toEqual({ kvistcode: "preview-parent", cmd });
      expect(JSON.stringify(m)).not.toContain(KEY);
    }
  });

  it("keep the desktop's token to the proxy's exact origin", () => {
    expect(desktop.target).toBe("http://127.0.0.1:50000");
    expect(parentMessage(desktop, { cmd: "init" })).toEqual({ kvistcode: "preview-parent", token: KEY, cmd: "init" });
  });
});

describe("the agent on kvistcode-server", () => {
  const order = (cmd: string, token?: string) => ({ kvistcode: "preview-parent", cmd, ...(token ? { token } : {}) });

  it("says hello to the app's origin only", () => {
    const { posted } = load(MOUNT);
    const hello = posted.filter((p) => p.msg.type === "hello");
    expect(hello.length).toBeGreaterThan(0);
    for (const h of hello) expect(h.target).toBe(APP);
  });

  it("takes orders from the app's origin without the secret, and answers only there", () => {
    const { posted, send } = load(MOUNT);
    send(parentMessage(mounted, { cmd: "init" }), APP);
    const ready = posted.find((p) => p.msg.type === "ready");
    expect(ready?.target).toBe(APP);
    expect(ready?.msg.token).toBe(KEY);
    const before = posted.length;
    send(parentMessage(mounted, { cmd: "ping" }), APP);
    expect(posted.length).toBeGreaterThan(before);
    expect(posted.slice(before).every((p) => p.target === APP)).toBe(true);
  });

  it("ignores any other origin, even one holding the secret", () => {
    const { posted, send } = load(MOUNT);
    for (const origin of ["null", "https://evil.example", "http://server:8081"]) {
      send(order("init", KEY), origin);
      send(order("screenshot", KEY), origin);
    }
    expect(posted.filter((p) => p.msg.type !== "hello")).toEqual([]);
    // Nor from the right origin through another window.
    send(order("init"), APP, {});
    expect(posted.filter((p) => p.msg.type !== "hello")).toEqual([]);
  });

  it("keeps the desktop's rules where the proxy left the placeholder", () => {
    const { posted, send } = load(null, "/");
    expect(posted.filter((p) => p.msg.type === "hello").every((p) => p.target === "*")).toBe(true);
    send(order("init"), "tauri://localhost");
    expect(posted.filter((p) => p.msg.type !== "hello")).toEqual([]);
    send(order("init", KEY), "tauri://localhost");
    expect(posted.find((p) => p.msg.type === "ready")?.target).toBe("tauri://localhost");
  });
});

describe("why the server's Preview pane can't show a page", () => {
  const key = "http://localhost:5173";

  it("names https and other addresses the proxy can't front", () => {
    expect(previewBlocked(true, "https://localhost:5173/", "", null)).toMatch(/only http:\/\//);
  });

  it("shows the start error for the current address only", () => {
    const err = { key, message: "Only localhost, 127.0.0.1 and [::1] can be previewed" };
    expect(previewBlocked(true, `${key}/`, key, err)).toBe(err.message);
    expect(previewBlocked(true, "http://localhost:3000/", "http://localhost:3000", err)).toBeNull();
    expect(previewBlocked(true, `${key}/`, key, null)).toBeNull();
  });

  it("never blocks the desktop app, which loads the page directly", () => {
    expect(previewBlocked(false, "https://localhost:5173/", "", null)).toBeNull();
    expect(previewBlocked(false, `${key}/`, key, { key, message: "x" })).toBeNull();
    expect(previewBlocked(true, null, "", null)).toBeNull();
  });
});
