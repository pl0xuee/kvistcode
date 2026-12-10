// Voice in the browser on kvistcode-server: the audio helpers, the microphone list, the wake
// phrase status and the HTTPS rule.
import { afterEach, describe, expect, it, vi } from "vitest";
import { capabilityOn } from "../capabilities";
import type { WakeStatus } from "../types";
import { configureServer } from "./transport";
import {
  Collector,
  deviceIdFor,
  fromPcm16Base64,
  inputDevices,
  mergeWakeStatus,
  meterLevel,
  micError,
  Resampler,
  toPcm16Base64,
  VOICE_NEEDS_HTTPS,
  voiceAllowedHere,
} from "./voiceAudio";

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("voiceAllowedHere", () => {
  it("refuses only a page the browser calls insecure", () => {
    expect(voiceAllowedHere({ isSecureContext: true })).toBe(true);
    expect(voiceAllowedHere({ isSecureContext: false })).toBe(false);
    expect(voiceAllowedHere({})).toBe(true);
  });

  it("greys out the voice controls on plain http, with the reason", () => {
    configureServer({
      token: "tok",
      level: "phone",
      commands: { voice_status: "phone", voice_start: "phone", voice_stop: "phone", voice_cancel: "phone" },
    });
    vi.stubGlobal("isSecureContext", false);
    expect(capabilityOn("server", "voice")).toEqual({ available: false, reason: VOICE_NEEDS_HTTPS });
    vi.stubGlobal("isSecureContext", true);
    expect(capabilityOn("server", "voice").available).toBe(true);
    // The desktop app is never asked.
    vi.stubGlobal("isSecureContext", false);
    expect(capabilityOn("tauri", "voice").available).toBe(true);
  });
});

describe("Resampler", () => {
  it("turns 48 kHz into 16 kHz without seams between blocks", () => {
    const ramp = Float32Array.from({ length: 4800 }, (_, i) => i / 4800);
    const whole = new Resampler(48_000, 16_000).process(ramp);
    const r = new Resampler(48_000, 16_000);
    const parts = [
      r.process(ramp.subarray(0, 1000)),
      r.process(ramp.subarray(1000, 3333)),
      r.process(ramp.subarray(3333)),
    ];
    const joined = Float32Array.from(parts.flatMap((p) => Array.from(p)));
    expect(whole.length).toBe(1600);
    expect(joined.length).toBe(1600);
    for (let i = 0; i < whole.length; i++) expect(joined[i]).toBeCloseTo(whole[i], 6);
    expect(whole[1]).toBeCloseTo(3 / 4800, 6);
  });

  it("interpolates when the rates don't divide (44.1 kHz to 24 kHz)", () => {
    const ramp = Float32Array.from({ length: 4410 }, (_, i) => i);
    const r = new Resampler(44_100, 24_000);
    const out = [...r.process(ramp.subarray(0, 2000)), ...r.process(ramp.subarray(2000))];
    expect(Math.abs(out.length - 2400)).toBeLessThanOrEqual(1);
    for (let i = 1; i < out.length; i++) expect(out[i] - out[i - 1]).toBeCloseTo(44_100 / 24_000, 3);
  });

  it("copies when the rates match", () => {
    const a = Float32Array.from([0.1, 0.2]);
    const out = new Resampler(16_000, 16_000).process(a);
    expect(Array.from(out)).toEqual(Array.from(a));
    expect(out).not.toBe(a);
  });
});

describe("PCM16 in base64", () => {
  it("round-trips, clamps and is little-endian", () => {
    const samples = Float32Array.from([0, 0.5, -0.5, 1, -1, 2, -2]);
    const b64 = toPcm16Base64(samples);
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    expect(bytes.length).toBe(14);
    expect([bytes[6], bytes[7]]).toEqual([0xff, 0x7f]); // 1.0 -> 32767
    expect([bytes[8], bytes[9]]).toEqual([0x00, 0x80]); // -1.0 -> -32768
    const back = fromPcm16Base64(b64);
    expect(back.length).toBe(7);
    expect(back[1]).toBeCloseTo(0.5, 3);
    expect(back[2]).toBeCloseTo(-0.5, 3);
    expect(back[5]).toBeCloseTo(1, 3);
    expect(back[6]).toBe(-1);
    expect(fromPcm16Base64("").length).toBe(0);
  });

  it("handles a long recording", () => {
    const long = new Float32Array(16_000 * 30).fill(0.25);
    expect(fromPcm16Base64(toPcm16Base64(long)).length).toBe(long.length);
  });
});

describe("meterLevel and Collector", () => {
  it("meters the peak, boosted and capped", () => {
    expect(meterLevel(Float32Array.from([0.1, -0.4, 0.2]))).toBeCloseTo(0.6, 6);
    expect(meterLevel(Float32Array.from([0.9]))).toBe(1);
    expect(meterLevel(new Float32Array(0))).toBe(0);
  });

  it("collects pieces and empties when taken", () => {
    const c = new Collector();
    c.push(Float32Array.from([1, 2]));
    c.push(new Float32Array(0));
    c.push(Float32Array.from([3]));
    expect(c.size).toBe(3);
    expect(Array.from(c.take())).toEqual([1, 2, 3]);
    expect(c.size).toBe(0);
    expect(c.take().length).toBe(0);
  });
});

describe("microphones", () => {
  const devices = [
    { kind: "audioinput", deviceId: "default", groupId: "g2", label: "Default - USB Mic" },
    { kind: "audioinput", deviceId: "communications", groupId: "g1", label: "Communications - Laptop" },
    { kind: "audioinput", deviceId: "a", groupId: "g1", label: "Laptop" },
    { kind: "audioinput", deviceId: "b", groupId: "g2", label: "USB Mic" },
    { kind: "audioinput", deviceId: "c", groupId: "g3", label: "" },
    { kind: "audiooutput", deviceId: "d", groupId: "g1", label: "Speakers" },
  ];

  it("lists them by name with the default marked", () => {
    expect(inputDevices(devices)).toEqual([
      { name: "Laptop", isDefault: false },
      { name: "USB Mic", isDefault: true },
    ]);
    // Without a "default" entry (Firefox) the first one is the default.
    expect(inputDevices(devices.filter((d) => d.deviceId !== "default"))[0]).toEqual({
      name: "Laptop",
      isDefault: true,
    });
  });

  it("finds the one saved in settings", () => {
    expect(deviceIdFor(devices, "USB Mic")).toBe("b");
    expect(deviceIdFor(devices, "Speakers")).toBeUndefined();
    expect(deviceIdFor(devices, null)).toBeUndefined();
  });

  it("says what went wrong in plain words", () => {
    expect(micError({ name: "NotAllowedError" })).toMatch(/didn't allow the microphone/);
    expect(micError({ name: "NotFoundError" })).toMatch(/No microphone found/);
    expect(micError({ name: "NotReadableError" })).toMatch(/in use/);
    expect(micError(new Error("boom"))).toBe("boom");
    expect(micError("Voice needs HTTPS")).toBe("Voice needs HTTPS");
    expect(micError(42)).toBe("Couldn't open the microphone.");
  });
});

describe("mergeWakeStatus", () => {
  const listening: WakeStatus = { state: "listening", phrase: "hey kvistcode", model: "base.en", message: null };

  it("shows what this browser's microphone is doing on top of the server's status", () => {
    expect(mergeWakeStatus(listening, { kind: "listening" }).state).toBe("listening");
    expect(mergeWakeStatus(listening, { kind: "dictating" })).toMatchObject({
      state: "waiting",
      message: "Paused while you dictate.",
    });
    expect(mergeWakeStatus(listening, { kind: "needsClick" }).message).toMatch(/Click anywhere/);
    expect(mergeWakeStatus(listening, { kind: "opening" }).state).toBe("starting");
    expect(mergeWakeStatus(listening, { kind: "error", message: "No microphone found." })).toMatchObject({
      state: "error",
      message: "No microphone found.",
    });
    expect(mergeWakeStatus(listening, { kind: "listening" }, false)).toMatchObject({
      state: "error",
      message: VOICE_NEEDS_HTTPS,
    });
  });

  it("keeps the server's status when it isn't listening", () => {
    const off = { ...listening, state: "off" } as WakeStatus;
    expect(mergeWakeStatus(off, { kind: "listening" })).toBe(off);
  });
});
