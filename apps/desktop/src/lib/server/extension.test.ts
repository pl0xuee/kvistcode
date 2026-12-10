// The extension points the web app's chunks build on: features light up from the server's
// command list, desktop-only reasons come from the generated table, the browser can answer a
// command itself, and window events can arrive over the event stream.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { capabilityOn, commandStateOn } from "../capabilities";
import {
  browserCommand,
  canInvoke,
  configureServer,
  handleMessage,
  NEEDS_FULL,
  NOT_AVAILABLE,
  onWindowEvent,
  serverInvoke,
} from "./transport";
import { DESKTOP_ONLY_REASONS } from "./webCommands.gen";

beforeEach(() => {
  configureServer({ token: "tok", level: "phone", commands: { get_state: "phone", terminal_write: "full" } });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("commandStateOn", () => {
  it("allows everything in the desktop app and the mock", () => {
    expect(commandStateOn("tauri", "open_in_editor").available).toBe(true);
    expect(commandStateOn("mock", "anything").available).toBe(true);
  });

  it("follows the server's list on the server", () => {
    expect(commandStateOn("server", "get_state")).toEqual({ available: true });
    expect(commandStateOn("server", "pr_merge")).toEqual({ available: false, reason: `${NOT_AVAILABLE}.` });
    expect(commandStateOn("server", "terminal_write")).toEqual({ available: false, reason: NEEDS_FULL });
    configureServer({ token: "tok", level: "full", commands: { terminal_write: "full", pr_merge: "phone" } });
    expect(commandStateOn("server", "terminal_write").available).toBe(true);
    expect(commandStateOn("server", "pr_merge").available).toBe(true);
  });

  it("gives desktop-only commands their reason from the generated table", () => {
    expect(Object.keys(DESKTOP_ONLY_REASONS)).toContain("open_in_editor");
    const c = commandStateOn("server", "open_in_editor");
    expect(c).toEqual({ available: false, reason: DESKTOP_ONLY_REASONS.open_in_editor });
  });
});

describe("capabilityOn", () => {
  it("lights up once every command it needs is served", () => {
    expect(capabilityOn("server", "updater").available).toBe(false);
    expect(capabilityOn("server", "voice")).toEqual({ available: false, reason: `${NOT_AVAILABLE}.` });
    configureServer({
      token: "tok",
      level: "phone",
      commands: { voice_status: "phone", voice_start: "phone", voice_stop: "phone", voice_cancel: "phone" },
    });
    expect(capabilityOn("server", "voice").available).toBe(true);
    expect(capabilityOn("server", "windowControls").available).toBe(false);
  });
});

describe("browserCommand", () => {
  it("answers in the browser, never over the network, and counts as available", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    expect(canInvoke("test_browser_echo")).toBe(false);
    browserCommand("test_browser_echo", (args) => ({ echoed: args.text }));
    browserCommand("test_browser_fails", () => {
      throw new Error("No sound here");
    });
    expect(canInvoke("test_browser_echo")).toBe(true);
    await expect(serverInvoke("test_browser_echo", { text: "hi" })).resolves.toEqual({ echoed: "hi" });
    await expect(serverInvoke("test_browser_fails")).rejects.toBe("No sound here");
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

describe("onWindowEvent", () => {
  it("gets the window events the server sends on the stream, and nothing else", () => {
    const got: unknown[] = [];
    const delivered: unknown[] = [];
    const off = onWindowEvent("va-event", (p) => got.push(p));
    handleMessage(JSON.stringify({ type: "window_event", event: "va-event", payload: { kind: "listening" } }), (e) =>
      delivered.push(e),
    );
    handleMessage(JSON.stringify({ type: "window_event", event: "other", payload: 1 }), (e) => delivered.push(e));
    handleMessage(JSON.stringify({ type: "agent_removed", agentId: "a" }), (e) => delivered.push(e));
    expect(got).toEqual([{ kind: "listening" }]);
    expect(delivered).toEqual([{ type: "agent_removed", agentId: "a" }]);
    off();
    handleMessage(JSON.stringify({ type: "window_event", event: "va-event", payload: 2 }), () => {});
    expect(got).toHaveLength(1);
  });
});
