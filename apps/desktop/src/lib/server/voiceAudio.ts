// The browser's side of voice on kvistcode-server, the parts with no microphone or speakers in
// them: resampling, PCM16 in base64 (what the server's voice commands carry), the level meter,
// picking the microphone saved in settings and the wake phrase status shown in this browser.
// The capture and playback that use these are in ./browser/voice.ts.

import type { WakeStatus } from "../types";

/** Shown on greyed-out voice controls when the page isn't on HTTPS (or localhost). */
export const VOICE_NEEDS_HTTPS = "Voice needs HTTPS: start the server with --lan --https or use Tailscale";

/** The sample rates the server takes: 16 kHz for speech-to-text, 24 kHz for the assistant. */
export const SPEECH_RATE = 16_000;
export const ASSISTANT_RATE = 24_000;

/** Whether this page may use the microphone at all (getUserMedia needs a secure context). Only a
 * page the browser calls insecure is refused (every browser says; tests have no say). */
export function voiceAllowedHere(win: { isSecureContext?: boolean } | undefined = globalThis as never): boolean {
  return win?.isSecureContext !== false;
}

/**
 * Linear-interpolation resampler for a stream cut into blocks: the position carries over from one
 * block to the next, so the output has no seams. Good enough for speech.
 */
export class Resampler {
  private readonly step: number;
  /** Where the next output sample falls, in input samples from the start of the next block
   * (-1 is the previous block's last sample). */
  private t = 0;
  private prev = 0;

  constructor(
    readonly from: number,
    readonly to: number,
  ) {
    this.step = from / to;
  }

  process(input: Float32Array): Float32Array {
    if (this.from === this.to) return input.slice();
    const out: number[] = [];
    while (this.t <= input.length - 1) {
      const i = Math.floor(this.t);
      const frac = this.t - i;
      const a = i < 0 ? this.prev : input[i];
      out.push(frac === 0 ? a : a * (1 - frac) + input[i + 1] * frac);
      this.t += this.step;
    }
    this.t -= input.length;
    if (input.length) this.prev = input[input.length - 1];
    return Float32Array.from(out);
  }
}

/** Samples in -1..1 to 16-bit little-endian PCM in base64. */
export function toPcm16Base64(samples: Float32Array): string {
  const bytes = new Uint8Array(samples.length * 2);
  const view = new DataView(bytes.buffer);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(i * 2, Math.round(s < 0 ? s * 32768 : s * 32767), true);
  }
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
}

/** 16-bit little-endian PCM in base64 to samples in -1..1 (a trailing odd byte is dropped). */
export function fromPcm16Base64(b64: string): Float32Array {
  if (!b64) return new Float32Array(0);
  const bin = atob(b64);
  const n = bin.length >> 1;
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    let v = bin.charCodeAt(2 * i) | (bin.charCodeAt(2 * i + 1) << 8);
    if (v >= 0x8000) v -= 0x10000;
    out[i] = v / 32768;
  }
  return out;
}

/** Loudness 0..1 for the dictation meter (peak, a little boosted, like the desktop's). */
export function meterLevel(samples: Float32Array): number {
  let peak = 0;
  for (const s of samples) peak = Math.max(peak, Math.abs(s));
  return Math.min(1, peak * 1.5);
}

/** Collects audio and hands it out in pieces (what is sent to the server per request). */
export class Collector {
  private parts: Float32Array[] = [];
  private length = 0;

  push(samples: Float32Array) {
    if (!samples.length) return;
    this.parts.push(samples);
    this.length += samples.length;
  }

  get size(): number {
    return this.length;
  }

  /** Keeps at most the last `max` samples (a listener that fell behind skips ahead). */
  keepLast(max: number) {
    while (this.length > max) {
      const extra = this.length - max;
      const first = this.parts[0];
      if (first.length <= extra) {
        this.parts.shift();
        this.length -= first.length;
      } else {
        this.parts[0] = first.subarray(extra);
        this.length -= extra;
      }
    }
  }

  /** Everything collected so far, emptying the collector. */
  take(): Float32Array {
    const out = new Float32Array(this.length);
    let at = 0;
    for (const p of this.parts) {
      out.set(p, at);
      at += p.length;
    }
    this.parts = [];
    this.length = 0;
    return out;
  }
}

export interface MediaDeviceLike {
  kind: string;
  deviceId: string;
  groupId?: string;
  label: string;
}

/** The browser's microphones as the Voice settings list them (names, the default marked). */
export function inputDevices(devices: MediaDeviceLike[]): { name: string; isDefault: boolean }[] {
  const inputs = devices.filter((d) => d.kind === "audioinput");
  const fallback = inputs.find((d) => d.deviceId === "default");
  const out: { name: string; isDefault: boolean }[] = [];
  for (const d of inputs) {
    if (!d.label || d.deviceId === "default" || d.deviceId === "communications") continue;
    if (out.some((o) => o.name === d.label)) continue;
    const isDefault = fallback ? !!d.groupId && d.groupId === fallback.groupId : out.length === 0;
    out.push({ name: d.label, isDefault });
  }
  return out;
}

/** The deviceId of the microphone saved in settings (by name), or undefined for the default. */
export function deviceIdFor(devices: MediaDeviceLike[], name: string | null | undefined): string | undefined {
  if (!name) return undefined;
  return devices.find((d) => d.kind === "audioinput" && d.label === name)?.deviceId;
}

/** What this browser's own microphone is doing for the wake phrase. */
export type WakeMic =
  | { kind: "off" }
  | { kind: "opening" }
  /** Open, but the page needs a click before audio flows (the browser's autoplay rule). */
  | { kind: "needsClick" }
  | { kind: "listening" }
  | { kind: "dictating" }
  | { kind: "error"; message: string };

/**
 * The wake phrase status shown here: the server's (is it on, is a model there, does the
 * assistant have the microphone) with this browser's microphone on top.
 */
export function mergeWakeStatus(server: WakeStatus, mic: WakeMic, secure = true): WakeStatus {
  if (server.state !== "listening") return server;
  if (!secure) return { ...server, state: "error", message: VOICE_NEEDS_HTTPS };
  switch (mic.kind) {
    case "listening":
      return { ...server, message: null };
    case "dictating":
      return { ...server, state: "waiting", message: "Paused while you dictate." };
    case "error":
      return { ...server, state: "error", message: mic.message };
    case "needsClick":
      return { ...server, state: "starting", message: "Click anywhere on this page to start listening." };
    default:
      return { ...server, state: "starting", message: null };
  }
}

/** A microphone error as a plain sentence. */
export function micError(e: unknown): string {
  const name = e && typeof e === "object" && "name" in e ? String((e as { name: unknown }).name) : "";
  if (name === "NotAllowedError" || name === "SecurityError")
    return "The browser didn't allow the microphone. Allow it for this site and try again.";
  if (name === "NotFoundError" || name === "OverconstrainedError")
    return "No microphone found. Connect one and try again.";
  if (name === "NotReadableError") return "The microphone is in use by another program.";
  return e instanceof Error ? e.message : typeof e === "string" ? e : "Couldn't open the microphone.";
}
