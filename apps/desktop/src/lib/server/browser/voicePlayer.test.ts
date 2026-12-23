// The assistant's voice in the browser: one unbroken stream (no gap or seam between the pieces it
// comes in), and nothing of it back into the microphone when it comes out of speakers.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useApp } from "@/store/app";
import { configureServer, serverInvoke } from "../transport";
import { fromPcm16Base64, toPcm16Base64 } from "../voiceAudio";
import { setMicFactory, type MicOptions } from "./voice";

const RATE = 24_000;

interface Played {
  at: number;
  samples: Float32Array;
  rate: number;
  stopped: number | null;
}

let played: Played[] = [];
let fades = 0;
let refuseRate = false;
/** Extra time the server takes to answer a poll. */
let delay = 0;
let flush = false;
let talking = true;
let active = true;
let heard: number[] = [];
let mic: MicOptions | null = null;
const t0 = 1_000_000;
/** The server hands out what was "spoken" since the last poll, in real time. */
let spokenUntil = t0;

class FakeContext {
  state = "running";
  outputLatency = 0;
  destination = {};
  sampleRate: number;
  constructor(opts?: { sampleRate?: number }) {
    if (refuseRate && opts?.sampleRate) throw new DOMException("no", "NotSupportedError");
    this.sampleRate = opts?.sampleRate ?? 48_000;
  }
  get currentTime() {
    return (Date.now() - t0) / 1000;
  }
  resume = async () => {};
  close = async () => {};
  createGain() {
    return {
      connect() {},
      gain: { setValueAtTime() {}, linearRampToValueAtTime: () => void fades++ },
    };
  }
  createBuffer(_: number, length: number, rate: number) {
    const samples = new Float32Array(length);
    return { samples, rate, getChannelData: () => samples };
  }
  createBufferSource() {
    const src = {
      buffer: null as null | { samples: Float32Array; rate: number },
      onended: null,
      connect() {},
      start(at: number) {
        entry.at = at;
        entry.samples = src.buffer!.samples;
        entry.rate = src.buffer!.rate;
        played.push(entry);
      },
      stop: (at: number) => void (entry.stopped = at),
    };
    const entry: Played = { at: 0, samples: new Float32Array(0), rate: 0, stopped: null };
    return src;
  }
}

const settings = useApp.getState().settings;
const headphones = (on: boolean) =>
  useApp.setState({ settings: { voice: {}, voiceAssistant: { headphones: on } } as never });

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(t0);
  spokenUntil = t0 - 100;
  played = [];
  heard = [];
  fades = 0;
  delay = 0;
  refuseRate = flush = false;
  talking = active = true;
  mic = null;
  headphones(false);
  vi.stubGlobal("AudioContext", FakeContext);
  configureServer({ token: "tok", level: "phone", commands: { va_audio: "phone", va_stop: "phone" } } as never);
  setMicFactory(async (opts) => {
    mic = opts;
    return { running: () => true, close: () => {} };
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      if (url.endsWith("va_start")) return new Response(JSON.stringify({ session: "s1" }));
      const { pcm } = JSON.parse(String(init.body)) as { pcm: string | null };
      if (pcm) heard.push(...fromPcm16Base64(pcm));
      if (delay) await new Promise((r) => setTimeout(r, delay));
      const length = ((Date.now() - spokenUntil) * RATE) / 1000;
      spokenUntil = Date.now();
      const voice = talking ? toPcm16Base64(new Float32Array(length).fill(0.5)) : "";
      const answer = { active, mic: true, flush, pcm: voice };
      flush = false;
      return new Response(JSON.stringify(answer));
    }),
  );
});

afterEach(async () => {
  active = false;
  await vi.advanceTimersByTimeAsync(5000);
  setMicFactory(null);
  configureServer(null);
  useApp.setState({ settings });
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** Gaps (or overlaps) between one piece and the next, in seconds. */
const gaps = () => played.slice(1).map((p, i) => p.at - (played[i].at + played[i].samples.length / played[i].rate));

describe("the assistant's voice in the browser", () => {
  it("plays the pieces as one stream, also when an answer comes late", async () => {
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(500);
    delay = 240;
    await vi.advanceTimersByTimeAsync(240);
    delay = 0;
    await vi.advanceTimersByTimeAsync(1000);
    expect(played.length).toBeGreaterThan(8);
    for (const g of gaps()) expect(Math.abs(g)).toBeLessThan(1e-9);
    // At the voice's own rate: the browser converts the whole stream, not each piece.
    expect(new Set(played.map((p) => p.rate))).toEqual(new Set([RATE]));
  });

  it("converts across the pieces when the browser refuses the voice's rate", async () => {
    refuseRate = true;
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(600);
    expect(played.length).toBeGreaterThan(3);
    expect(played[0].rate).toBe(48_000);
    for (const g of gaps()) expect(Math.abs(g)).toBeLessThan(1e-9);
    // No dip at a seam.
    for (const p of played.slice(1)) expect(p.samples[0]).toBeCloseTo(0.5, 3);
  });

  it("fades out what is left when the user talks over it", async () => {
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(300);
    const before = played.length;
    talking = false;
    flush = true;
    await vi.advanceTimersByTimeAsync(150);
    expect(fades).toBe(1);
    expect(played.slice(0, before).some((p) => p.stopped !== null)).toBe(true);
  });

  it("keeps its own voice out of the microphone on speakers, until it has faded from the room", async () => {
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(300);
    talking = false;
    await vi.advanceTimersByTimeAsync(110);
    heard = [];
    mic!.onAudio(new Float32Array(2400).fill(0.5), RATE);
    await vi.advanceTimersByTimeAsync(110);
    expect(heard.length).toBe(2400);
    expect(heard.every((s) => s === 0)).toBe(true);
    await vi.advanceTimersByTimeAsync(1000);
    heard = [];
    mic!.onAudio(new Float32Array(2400).fill(0.5), RATE);
    await vi.advanceTimersByTimeAsync(110);
    expect(heard[0]).toBeCloseTo(0.5, 3);
  });

  it("hears the user over its own voice with headphones", async () => {
    headphones(true);
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(300);
    heard = [];
    mic!.onAudio(new Float32Array(2400).fill(0.5), RATE);
    await vi.advanceTimersByTimeAsync(110);
    expect(heard[0]).toBeCloseTo(0.5, 3);
  });
});
