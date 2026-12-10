// The browser's half of chunk H: the commands the page answers itself (alerts, links, title) and
// the connection's states (offline, back, restarting into an update, pairing removed).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent, Settings } from "@/lib/types";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { useWorkspace } from "@/store/workspace";
import { configureServer, connectionState, handleMessage, serverEvents, serverInvoke, serverRestarting, UNPAIRED_KEY } from "./transport";
import "./browser";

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

const shown: { title: string; body: string; tag?: string; close: ReturnType<typeof vi.fn> }[] = [];

class FakeNotification {
  static permission: NotificationPermission = "granted";
  static requestPermission = vi.fn(async () => FakeNotification.permission);
  onclick: (() => void) | null = null;
  onclose: (() => void) | null = null;
  close = vi.fn();
  constructor(title: string, opts: { body: string; tag?: string }) {
    shown.push({ title, body: opts.body, tag: opts.tag, close: this.close });
  }
}

const reload = vi.fn();
const open = vi.fn();
let fetchMock: ReturnType<typeof vi.fn>;
const doc = { hidden: false, focused: false };

const SETTINGS = {
  sounds: {
    enabled: false,
    volume: 1,
    pack: "soft",
    onPermission: true,
    onDone: true,
    onError: true,
    customPermission: null,
    customDone: null,
    customError: null,
    chimeWhenWatching: true,
  },
  notifications: { enabled: true, onPermission: true, onDone: true, onError: true, smartMute: true },
  quietHours: { enabled: false, start: "22:00", end: "08:00" },
  escalateAfterMins: 0,
} as unknown as Settings;

const AGENT = {
  id: "a1",
  title: "Fix tests",
  projectPath: "/home/me/shop",
  cwd: "/home/me/shop",
  status: "idle",
  archived: false,
  lastMessage: null,
} as unknown as Agent;

beforeEach(() => {
  shown.length = 0;
  doc.hidden = false;
  doc.focused = false;
  vi.stubGlobal("localStorage", memoryStorage());
  vi.stubGlobal("sessionStorage", memoryStorage());
  vi.stubGlobal("location", { reload, origin: "http://server:8080", pathname: "/desktop/", search: "", hash: "" });
  vi.stubGlobal("Notification", FakeNotification);
  vi.stubGlobal("window", {
    Notification: FakeNotification,
    isSecureContext: true,
    open,
    focus: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  });
  vi.stubGlobal("document", {
    title: "Kvistcode",
    get hidden() {
      return doc.hidden;
    },
    hasFocus: () => doc.focused,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    querySelector: () => null,
  });
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  reload.mockReset();
  open.mockReset();
  configureServer({ token: "tok-owner-123", level: "phone", commands: { export_agent: "phone", test_notification: "phone" } });
  useApp.setState({ settings: SETTINGS, agents: { a1: AGENT } });
  useUi.setState({ view: "agents", selectedAgentId: "a1" });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const attention = (reason: "permission" | "done" | "error", requestId: string | null = null) =>
  handleMessage(
    JSON.stringify({ type: "attention", agentId: "a1", reason, title: "Fix tests", body: "Needs you", requestId }),
    () => {},
  );

describe("alerts in the browser", () => {
  it("shows a notification naming the project, and closes it once the request is answered", async () => {
    attention("permission", "r1");
    expect(shown).toHaveLength(1);
    expect(shown[0]).toMatchObject({ title: "Fix tests · shop", body: "Needs you", tag: "a1:permission" });
    const item = { id: "i1", agentId: "a1", seq: 1, ts: 0, kind: "permission", requestId: "r1", resolution: "allow" };
    handleMessage(JSON.stringify({ type: "item_upserted", item }), () => {});
    expect(shown[0].close).toHaveBeenCalled();
  });

  it("keeps quiet while you look at that agent (smart mute), or in quiet hours, or when switched off", async () => {
    doc.focused = true;
    await serverInvoke("set_focus", { agentId: "a1" });
    attention("done");
    expect(shown).toHaveLength(0);
    // Another agent on screen: it alerts.
    await serverInvoke("set_focus", { agentId: "other" });
    attention("done");
    expect(shown).toHaveLength(1);

    useApp.setState({ settings: { ...SETTINGS, quietHours: { enabled: true, start: "00:00", end: "00:00" } } });
    attention("error");
    expect(shown).toHaveLength(1);

    useApp.setState({ settings: { ...SETTINGS, notifications: { ...SETTINGS.notifications, onError: false } } });
    attention("error");
    expect(shown).toHaveLength(1);
  });

  it("says everything finished, softly, for background work", async () => {
    await serverInvoke("background_finished", { agentId: "a1", agents: 2, detail: null });
    expect(shown[0]).toMatchObject({ title: "Fix tests · shop", body: "Everything finished. Its workflow (2 agents) is done." });
    // A deleted agent: nothing to say.
    await serverInvoke("background_finished", { agentId: "gone", agents: null, detail: null });
    expect(shown).toHaveLength(1);
  });

  it("asks the server for the phone push half of a test, and says why a notification can't show", async () => {
    fetchMock.mockResolvedValue(new Response("true", { status: 200 }));
    await serverInvoke("test_notification", { ntfyUrl: null });
    expect(shown[0]).toMatchObject({ title: "Kvistcode", tag: "kvistcode-test" });
    expect(fetchMock.mock.calls[0][0]).toBe("/api/invoke/test_notification");

    FakeNotification.permission = "default";
    try {
      await expect(serverInvoke("test_notification", { ntfyUrl: null })).rejects.toMatch(/Allow notifications/);
      // From the phone push row, the push is what counts.
      await expect(serverInvoke("test_notification", { ntfyUrl: "https://ntfy.sh/x" })).resolves.toBeUndefined();
    } finally {
      FakeNotification.permission = "granted";
    }
  });
});

describe("open_path in the browser", () => {
  it("opens web links in a new tab without a way back into this one", async () => {
    await serverInvoke("open_path", { path: "https://example.com/x" });
    expect(open).toHaveBeenCalledWith("https://example.com/x", "_blank", "noopener,noreferrer");
  });

  it("opens a file in its agent's Files tab, and refuses other kinds of link", async () => {
    await serverInvoke("open_path", { path: "/home/me/shop/src/app.ts" });
    expect(useWorkspace.getState().byAgent.a1).toMatchObject({ tab: "files", file: "src/app.ts" });
    await expect(serverInvoke("open_path", { path: "file:///etc/passwd" })).rejects.toMatch(/can't be opened/);
    await expect(serverInvoke("open_path", { path: "javascript:alert(1)" })).rejects.toMatch(/can't be opened/);
    expect(open).not.toHaveBeenCalled();
  });

  it("titles the tab", async () => {
    await serverInvoke("set_window_title", { title: "(2) Fix tests" });
    expect(document.title).toBe("(2) Fix tests");
  });
});

describe("exports in the browser", () => {
  it("downloads the server's file, clicked outside the page so the link guard can't cancel it", async () => {
    const anchor = { href: "", download: "", rel: "", click: vi.fn() };
    const appendChild = vi.fn();
    Object.assign(document, { createElement: () => anchor, body: { appendChild } });
    vi.stubGlobal("URL", Object.assign(Object.create(URL), { createObjectURL: () => "blob:x", revokeObjectURL: vi.fn() }));
    const file = { fileName: "Fix tests.md", mimeType: "text/markdown", content: "# Fix tests" };
    fetchMock.mockResolvedValue(new Response(JSON.stringify(file), { status: 200 }));
    await expect(serverInvoke("export_agent", { agentId: "a1", format: "markdown" })).resolves.toBe("Fix tests.md");
    expect(JSON.parse(fetchMock.mock.calls[0][1].body)).toEqual({ agentId: "a1", format: "markdown" });
    expect(anchor).toMatchObject({ href: "blob:x", download: "Fix tests.md" });
    expect(anchor.click).toHaveBeenCalled();
    expect(appendChild).not.toHaveBeenCalled();
  });
});

describe("the connection", () => {
  function stream(keepOpen: boolean): Response {
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        if (!keepOpen) c.close();
      },
    });
    return new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } });
  }

  it("goes offline, comes back, and reloads once the server is back from restarting into an update", async () => {
    vi.useFakeTimers();
    try {
      fetchMock
        .mockRejectedValueOnce(new TypeError("network"))
        .mockResolvedValueOnce(stream(false))
        .mockResolvedValueOnce(stream(true));
      const stop = serverEvents(() => {});
      await vi.advanceTimersByTimeAsync(0);
      expect(connectionState()).toBe("offline");
      await vi.advanceTimersByTimeAsync(1100);
      // Back (the stream then ended): offline again until the next try.
      expect(fetchMock).toHaveBeenCalledTimes(2);
      serverRestarting();
      expect(connectionState()).toBe("restarting");
      await vi.advanceTimersByTimeAsync(1100);
      expect(fetchMock).toHaveBeenCalledTimes(3);
      expect(reload).toHaveBeenCalledTimes(1);
      stop();
    } finally {
      vi.useRealTimers();
    }
  });

  it("sends a browser whose pairing was removed back to pairing, saying why", async () => {
    fetchMock.mockResolvedValue(new Response("", { status: 401 }));
    await expect(serverInvoke("export_agent", { agentId: "a1" })).rejects.toBeTruthy();
    expect(sessionStorage.getItem(UNPAIRED_KEY)).toBe("1");
    expect(reload).toHaveBeenCalled();
  });
});
