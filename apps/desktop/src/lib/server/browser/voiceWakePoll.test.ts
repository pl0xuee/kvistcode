// The wake phrase status on kvistcode-server is polled only while the phrase is on and the tab is
// shown, and a tab that goes away gives its place on the server back.
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { useApp } from "@/store/app";
import { configureServer, serverInvoke } from "../transport";
import { setMicFactory } from "./voice";

const LISTENING = { state: "listening", phrase: "hey kvistcode", model: "tiny.en", message: null };
const OFF = { state: "off", phrase: "hey kvistcode", model: null, message: null };
let sent: { command: string; args: Record<string, unknown>; keepalive?: boolean }[] = [];
let opened = 0;
let closed = 0;
const page = Object.assign(new EventTarget(), { hidden: false });
const win = new EventTarget();

const settings = (wakeWord: boolean) =>
  ({ voiceAssistant: { enabled: true, wakeWord }, voice: {} }) as never;
const polls = () => sent.filter((s) => s.command === "va_wake_status").length;

beforeAll(() => {
  vi.useFakeTimers();
  vi.stubGlobal("document", page);
  vi.stubGlobal("window", win);
  configureServer({
    token: "tok",
    level: "phone",
    commands: { va_wake_status: "phone", va_wake_audio: "phone" },
  });
  useApp.setState({ settings: settings(true) });
  setMicFactory(async () => {
    opened++;
    return { running: () => true, close: () => void closed++ };
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      sent.push({ command, args: JSON.parse(String(init.body)), keepalive: init.keepalive });
      if (command === "va_wake_status") {
        const on = (useApp.getState().settings as { voiceAssistant: { wakeWord: boolean } }).voiceAssistant.wakeWord;
        return new Response(JSON.stringify(on ? LISTENING : OFF));
      }
      return new Response(JSON.stringify({ listening: true, heard: false }));
    }),
  );
});

afterAll(() => {
  setMicFactory(null);
  configureServer(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function setHidden(hidden: boolean) {
  page.hidden = hidden;
  page.dispatchEvent(new Event("visibilitychange"));
}

describe("the wake phrase status", () => {
  it("is polled while shown and on, not while hidden", async () => {
    await serverInvoke("va_wake_status");
    await vi.advanceTimersByTimeAsync(0);
    expect(opened).toBe(1);
    sent = [];
    await vi.advanceTimersByTimeAsync(60_000);
    expect(polls()).toBe(4);

    setHidden(true);
    sent = [];
    await vi.advanceTimersByTimeAsync(120_000);
    expect(polls()).toBe(0);
    // Shown again: once at once, then as before.
    setHidden(false);
    await vi.advanceTimersByTimeAsync(0);
    expect(polls()).toBe(1);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(polls()).toBe(2);
  });

  it("gives the server its place back when the page goes away", async () => {
    sent = [];
    win.dispatchEvent(new Event("pagehide"));
    expect(closed).toBe(1);
    const stop = sent.find((s) => s.command === "va_wake_audio" && s.args.stop === true);
    expect(stop?.keepalive).toBe(true);
    expect(typeof stop?.args.listener).toBe("string");
  });

  it("is not polled while the wake phrase is off", async () => {
    sent = [];
    useApp.setState({ settings: settings(false) });
    await vi.advanceTimersByTimeAsync(0);
    // The change itself is asked about once (the status turns off)...
    expect(polls()).toBe(1);
    // ...then nothing.
    await vi.advanceTimersByTimeAsync(120_000);
    expect(polls()).toBe(1);
  });
});
