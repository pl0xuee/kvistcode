// The assistant's audio between the browser and kvistcode-server on a bad connection, from one
// window to another, and from the wake phrase to the session: nothing said is lost or heard twice.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emitVoiceBus, onVoiceBus, type VaRelayEvent } from "@/lib/voiceBus";
import { useApp } from "@/store/app";
import { configureServer, serverInvoke } from "../transport";
import { fromPcm16Base64, toPcm16Base64 } from "../voiceAudio";
import { attachAssistant, reloadedWithSession, setMicFactory, type MicOptions } from "./voice";

interface AudioArgs {
  session: string;
  seq: number;
  pcm: string | null;
  lagMs: number;
}

let polls: AudioArgs[] = [];
let commands: string[] = [];
/** How the server answers the next polls: like the real one, a repeat gets the stored answer. */
let mode: "ok" | "lose-answer" | "hang" | "offline" = "ok";
let answer: Record<string, unknown> = {};
/** Voice handed out once, with the next new request. */
let voice: number[] | null = null;
let stored: { seq: number; body: string } | null = null;
let heard: number[] = [];
let attach: Record<string, unknown> = {};
let startFails = false;
let wakeAnswer: Record<string, unknown> = { heard: false };
let wakeState = "listening";
let mics: { opts: MicOptions; closed: boolean }[] = [];
let micRuns = true;
let events: VaRelayEvent[] = [];
let off = () => {};
const settings = useApp.getState().settings;

const setSettings = (inputDevice: string | null, wakeWord = false) =>
  useApp.setState({
    settings: { voice: { inputDevice }, voiceAssistant: { enabled: true, wakeWord, headphones: true } } as never,
  });

function answerAudio(args: AudioArgs): string {
  if (stored && args.seq <= stored.seq) return stored.body;
  if (args.pcm) heard.push(...fromPcm16Base64(args.pcm));
  const pcm = voice ? toPcm16Base64(Float32Array.from(voice)) : "";
  voice = null;
  stored = { seq: args.seq, body: JSON.stringify({ ...answer, pcm }) };
  return stored.body;
}

beforeEach(() => {
  vi.useFakeTimers();
  polls = [];
  commands = [];
  mics = [];
  events = [];
  heard = [];
  mode = "ok";
  answer = { active: true, mic: true };
  attach = { session: "s2", paused: false };
  voice = stored = null;
  startFails = false;
  micRuns = true;
  wakeAnswer = { heard: false };
  wakeState = "listening";
  setSettings(null);
  off = onVoiceBus<VaRelayEvent>("va-relay", (e) => events.push(e));
  configureServer({
    token: "tok",
    level: "phone",
    commands: {
      va_audio: "phone",
      va_stop: "phone",
      va_set_muted: "phone",
      va_wake_status: "phone",
      va_wake_audio: "phone",
    },
  } as never);
  setMicFactory(async (opts) => {
    const m = { opts, closed: false };
    mics.push(m);
    return { running: () => micRuns, close: () => void (m.closed = true) };
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      const args = JSON.parse(String(init.body));
      commands.push(command);
      if (mode === "offline" && command !== "va_audio") throw new TypeError("offline");
      const reply = (v: unknown) => new Response(typeof v === "string" ? v : JSON.stringify(v));
      if (command === "va_start")
        return startFails
          ? new Response(JSON.stringify({ error: "no key" }), { status: 400 })
          : reply({ session: "s1" });
      if (command === "va_attach") return reply(attach);
      if (command === "va_wake_status")
        return reply({ state: wakeState, phrase: "hey kvistcode", model: "tiny.en", message: null });
      if (command === "va_wake_audio") return reply(wakeAnswer);
      if (command !== "va_audio") return reply("null");
      polls.push(args);
      if (mode === "offline") throw new TypeError("offline");
      if (mode === "hang") return new Promise<Response>(() => {});
      const body = answerAudio(args);
      if (mode === "lose-answer") throw new TypeError("the answer never arrived");
      return reply(body);
    }),
  );
});

afterEach(async () => {
  // The module outlives the test: no session, and nothing listening for the phrase.
  mode = "ok";
  wakeState = "off";
  await serverInvoke("va_wake_status");
  answer = { active: false };
  stored = null;
  await vi.advanceTimersByTimeAsync(20_000);
  off();
  setMicFactory(null);
  configureServer(null);
  useApp.setState({ settings });
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const RATE = 24_000;
const speak = (value: number, m = mics[0], samples = 2_400) =>
  m.opts.onAudio(new Float32Array(samples).fill(value), RATE);
const heardValues = () => [...new Set(heard.map((s) => Math.round(s * 10) / 10))];

async function talking() {
  await serverInvoke("va_start");
  await vi.advanceTimersByTimeAsync(150);
  expect(mics).toHaveLength(1);
}

describe("a bad connection", () => {
  it("sends a request again as it was, so audio is neither lost nor heard twice", async () => {
    await talking();
    mode = "lose-answer";
    speak(0.1);
    await vi.advanceTimersByTimeAsync(120);
    // The server heard it, but its answer got lost: this goes on for a while.
    speak(0.2);
    await vi.advanceTimersByTimeAsync(1200);
    const repeats = polls.slice(-2);
    expect(repeats[0].seq).toBe(repeats[1].seq);
    expect(repeats[0].pcm).toBe(repeats[1].pcm);
    mode = "ok";
    await vi.advanceTimersByTimeAsync(1000);
    expect(heard).toHaveLength(4_800);
    expect(heardValues()).toEqual([0.1, 0.2]);
    expect(polls.at(-1)!.seq).toBeGreaterThan(repeats[0].seq);
  });

  it("keeps what is said while the server can't be reached", async () => {
    await talking();
    mode = "offline";
    speak(0.1);
    await vi.advanceTimersByTimeAsync(3000);
    speak(0.2);
    mode = "ok";
    await vi.advanceTimersByTimeAsync(1000);
    expect(heardValues()).toEqual([0.1, 0.2]);
  });

  it("gives up on a request that hangs, and asks again", async () => {
    await talking();
    mode = "hang";
    await vi.advanceTimersByTimeAsync(200);
    const seq = polls.at(-1)!.seq;
    const n = polls.length;
    mode = "ok";
    await vi.advanceTimersByTimeAsync(3000);
    expect(polls).toHaveLength(n);
    await vi.advanceTimersByTimeAsync(2000);
    expect(polls[n].seq).toBe(seq);
    expect(polls.length).toBeGreaterThan(n + 5);
  });

  it("says that the connection was lost when it doesn't come back", async () => {
    await talking();
    mode = "offline";
    await vi.advanceTimersByTimeAsync(12_000);
    expect(events.at(-1)).toEqual({ type: "lost" });
    expect(mics[0].closed).toBe(true);
  });
});

describe("a page in the background", () => {
  it("is polled by the microphone's audio when its timers don't run", async () => {
    await talking();
    const n = polls.length;
    // No timer fires here: only the clock moves, and the microphone delivers.
    for (let i = 0; i < 10; i++) {
      vi.setSystemTime(Date.now() + 90);
      speak(0.3);
      for (let j = 0; j < 20; j++) await Promise.resolve();
    }
    expect(polls.length - n).toBeGreaterThan(5);
  });
});

describe("the session's window", () => {
  it("stops when another window takes over, and says so", async () => {
    await talking();
    answer = { active: false, moved: true };
    await vi.advanceTimersByTimeAsync(200);
    expect(events.slice(-2)).toEqual([{ type: "here", here: false }, { type: "moved" }]);
    expect(mics[0].closed).toBe(true);
  });

  it("says that the session is over when the server has none", async () => {
    await talking();
    answer = { active: false };
    await vi.advanceTimersByTimeAsync(200);
    expect(events.at(-1)).toEqual({ type: "closed" });
  });

  it("can take a running session over", async () => {
    attach = { session: "s2", paused: true };
    await attachAssistant();
    await vi.advanceTimersByTimeAsync(150);
    expect(polls[0]).toMatchObject({ session: "s2", seq: 1 });
    expect(events).toEqual([
      { type: "here", here: true },
      { type: "attached", paused: true },
    ]);
    // Asked again while it is here: nothing to do.
    await attachAssistant();
    expect(commands.filter((c) => c === "va_attach")).toHaveLength(1);
  });

  it("says when there is nothing to take over", async () => {
    attach = { session: null };
    await attachAssistant();
    expect(events).toEqual([{ type: "none" }]);
    expect(polls).toHaveLength(0);
  });

  it("opens the microphone picked in Settings during a session", async () => {
    await talking();
    setSettings("Desk mic");
    await vi.advanceTimersByTimeAsync(150);
    expect(mics[0].closed).toBe(true);
    expect(mics[1].opts.deviceName).toBe("Desk mic");
  });

  it("asks for a click while the browser holds the microphone back", async () => {
    vi.stubGlobal("window", new EventTarget());
    micRuns = false;
    await talking();
    await vi.advanceTimersByTimeAsync(1500);
    expect(events.at(-1)).toEqual({ type: "needs_click", on: true });
    micRuns = true;
    window.dispatchEvent(new Event("pointerdown"));
    await vi.advanceTimersByTimeAsync(150);
    expect(events.at(-1)).toEqual({ type: "needs_click", on: false });
  });
});

describe("playback", () => {
  it("tells the server how far behind it is", async () => {
    const t0 = Date.now();
    vi.stubGlobal(
      "AudioContext",
      class {
        state = "running";
        outputLatency = 0.05;
        destination = {};
        constructor(readonly opts: { sampleRate: number }) {}
        get sampleRate() {
          return this.opts.sampleRate;
        }
        get currentTime() {
          return (Date.now() - t0) / 1000;
        }
        resume = async () => {};
        close = async () => {};
        createGain = () => ({ connect() {}, gain: { setValueAtTime() {}, linearRampToValueAtTime() {} } });
        createBuffer = (_: number, n: number) => ({ getChannelData: () => new Float32Array(n) });
        createBufferSource = () => ({ connect() {}, start() {}, stop() {} });
      },
    );
    await talking();
    expect(polls[0].lagMs).toBe(0);
    voice = new Array(RATE).fill(0.1);
    await vi.advanceTimersByTimeAsync(210);
    // One second of voice, the quarter second it waits before it starts, and the speakers' delay.
    const lag = Math.max(...polls.map((p) => p.lagMs));
    expect(lag).toBeGreaterThan(1100);
    expect(lag).toBeLessThan(1310);
    await vi.advanceTimersByTimeAsync(2000);
    expect(polls.at(-1)!.lagMs).toBe(0);
  });
});

describe("from the wake phrase to the session", () => {
  /** The phrase is being listened for, and the microphone is open. */
  async function listening() {
    setSettings(null, true);
    await serverInvoke("va_wake_status");
    await vi.advanceTimersByTimeAsync(0);
    expect(mics).toHaveLength(1);
  }

  it("keeps the microphone open, and what is said in between", async () => {
    await listening();
    const wakes: unknown[] = [];
    const offWake = onVoiceBus("va-wake", (e) => wakes.push(e));
    wakeAnswer = { heard: true, woke: false, request: "what's up" };
    speak(0.1);
    await vi.advanceTimersByTimeAsync(260);
    offWake();
    expect(wakes).toEqual([{ request: "what's up" }]);
    // While the session starts, and until the server wants the microphone.
    speak(0.2);
    answer = { active: true, mic: false };
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(300);
    speak(0.3);
    answer = { active: true, mic: true };
    await vi.advanceTimersByTimeAsync(300);
    speak(0.4);
    await vi.advanceTimersByTimeAsync(300);
    expect(mics).toHaveLength(1);
    expect(mics[0].closed).toBe(false);
    // Not the phrase and the request, which went to the server with it.
    expect(heardValues()).toEqual([0.2, 0.3, 0.4]);
  });

  it("goes back to listening when the session doesn't start", async () => {
    await listening();
    wakeAnswer = { heard: true, woke: false };
    speak(0.1);
    await vi.advanceTimersByTimeAsync(260);
    wakeAnswer = { heard: false };
    startFails = true;
    await expect(serverInvoke("va_start")).rejects.toBe("no key");
    await vi.advanceTimersByTimeAsync(0);
    expect(mics[0].closed).toBe(true);
    expect(mics).toHaveLength(2);
    // Nobody even tried: let go after a while.
    wakeAnswer = { heard: true, woke: false };
    speak(0.1, mics[1]);
    await vi.advanceTimersByTimeAsync(260);
    wakeAnswer = { heard: false };
    expect(mics[1].closed).toBe(false);
    await vi.advanceTimersByTimeAsync(12_000);
    expect(mics[1].closed).toBe(true);
    expect(mics).toHaveLength(3);
  });

  it("wakes a paused session of this window with the same microphone", async () => {
    await listening();
    answer = { active: true, mic: false };
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(5000);
    const n = mics.length;
    const m = mics[n - 1];
    expect(m.closed).toBe(false);
    wakeAnswer = { heard: true, woke: true, request: null };
    speak(0.1, m);
    await vi.advanceTimersByTimeAsync(300);
    expect(events.at(-1)).toEqual({ type: "woken", request: null });
    speak(0.5, m);
    answer = { active: true, mic: true };
    await vi.advanceTimersByTimeAsync(300);
    expect(mics).toHaveLength(n);
    expect(heardValues()).toEqual([0.5]);
  });
});

const count = (command: string) => commands.filter((c) => c === command).length;

describe("End and Mute", () => {
  it("End closes everything here at once, and is told to the server when it can be", async () => {
    await talking();
    mode = "offline";
    speak(0.1);
    await vi.advanceTimersByTimeAsync(300);
    speak(0.2);
    const stopped = serverInvoke("va_stop");
    expect(mics[0].closed).toBe(true);
    expect(events.at(-1)).toEqual({ type: "stopped" });
    speak(0.3);
    await vi.advanceTimersByTimeAsync(3000);
    const n = polls.length;
    mode = "ok";
    await vi.advanceTimersByTimeAsync(1000);
    await stopped;
    const stops = count("va_stop");
    expect(stops).toBeGreaterThan(2);
    await vi.advanceTimersByTimeAsync(3000);
    expect(count("va_stop")).toBe(stops);
    // Nothing said after End, or not sent before it, goes out.
    expect(polls).toHaveLength(n);
    expect(heard).toHaveLength(0);
    expect(events.map((e) => e.type)).not.toContain("lost");
  });

  it("End gives up when the server has ended the session itself by now", async () => {
    await talking();
    mode = "offline";
    const failed = expect(serverInvoke("va_stop")).rejects.toBeDefined();
    await vi.advanceTimersByTimeAsync(16_000);
    await failed;
    const stops = count("va_stop");
    await vi.advanceTimersByTimeAsync(5000);
    expect(count("va_stop")).toBe(stops);
  });

  it("End of the last session never reaches the next one", async () => {
    await talking();
    mode = "offline";
    const failed = expect(serverInvoke("va_stop")).rejects.toBeDefined();
    await vi.advanceTimersByTimeAsync(700);
    mode = "ok";
    const stops = count("va_stop");
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(2000);
    await failed;
    expect(count("va_stop")).toBe(stops);
    expect(mics.at(-1)!.closed).toBe(false);
  });

  it("Mute silences this browser at once, and reaches the server later", async () => {
    await talking();
    mode = "offline";
    speak(0.1);
    const failed = expect(serverInvoke("va_set_muted", { muted: true })).rejects.toBeDefined();
    expect(mics[0].closed).toBe(true);
    speak(0.2);
    await vi.advanceTimersByTimeAsync(2000);
    await failed;
    expect(mics).toHaveLength(1);
    const before = count("va_set_muted");
    mode = "ok";
    await vi.advanceTimersByTimeAsync(1500);
    expect(count("va_set_muted")).toBe(before + 1);
    answer = { active: true, mic: false };
    await vi.advanceTimersByTimeAsync(3000);
    expect(mics).toHaveLength(1);
    expect(heardValues()).toEqual([0.1]);
    // Unmuted: the microphone opens again.
    await serverInvoke("va_set_muted", { muted: false });
    answer = { active: true, mic: true };
    await vi.advanceTimersByTimeAsync(2500);
    expect(mics).toHaveLength(2);
  });

  it("Mute doesn't open the microphone again while the server acts on it", async () => {
    await talking();
    await serverInvoke("va_set_muted", { muted: true });
    await vi.advanceTimersByTimeAsync(500);
    expect(mics).toHaveLength(1);
  });
});

describe("two presses at once", () => {
  it("take the session over once", async () => {
    await Promise.all([attachAssistant(), attachAssistant()]);
    expect(count("va_attach")).toBe(1);
    expect(events.filter((e) => e.type === "attached")).toHaveLength(1);
  });

  it("don't take over what is just starting here", async () => {
    await Promise.all([serverInvoke("va_start"), attachAssistant()]);
    await vi.advanceTimersByTimeAsync(300);
    expect(count("va_attach")).toBe(0);
    expect(new Set(polls.map((p) => p.session))).toEqual(new Set(["s1"]));
  });
});

describe("a page that comes back", () => {
  it("carries on only right after a reload", () => {
    expect(reloadedWithSession("1000", 6000)).toBe(true);
    expect(reloadedWithSession("1000", 60_000)).toBe(false);
    // As an earlier version left it.
    expect(reloadedWithSession("1")).toBe(false);
    expect(reloadedWithSession(null)).toBe(false);
  });
});

describe("the wake phrase in a window that starts nothing", () => {
  it("lets its microphone go at once and listens on", async () => {
    setSettings(null, true);
    await serverInvoke("va_wake_status");
    await vi.advanceTimersByTimeAsync(0);
    wakeAnswer = { heard: true, woke: false };
    speak(0.1);
    await vi.advanceTimersByTimeAsync(260);
    wakeAnswer = { heard: false };
    expect(mics[0].closed).toBe(false);
    emitVoiceBus("va-wake-unused");
    await vi.advanceTimersByTimeAsync(300);
    expect(mics[0].closed).toBe(true);
    expect(mics).toHaveLength(2);
  });
});
