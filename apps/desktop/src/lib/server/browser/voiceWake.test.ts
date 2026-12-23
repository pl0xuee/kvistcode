// The wake phrase in the browser on kvistcode-server: what the microphone hears goes to the
// server one request at a time, a backlog is capped, and a refusal shows in the status.
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { useApp } from "@/store/app";
import { configureServer, serverInvoke } from "../transport";
import { fromPcm16Base64 } from "../voiceAudio";
import { setMicFactory, type MicOptions } from "./voice";

interface Pending {
  args: Record<string, unknown>;
  resolve: (r: Response) => void;
}

const LISTENING = { state: "listening", phrase: "hey kvistcode", model: "tiny.en", message: null };
let audioRequests: Pending[] = [];
let mic: MicOptions | null = null;
let closed = 0;

beforeAll(() => {
  vi.useFakeTimers();
  configureServer({
    token: "tok",
    level: "phone",
    commands: { va_wake_status: "phone", va_wake_audio: "phone" },
  });
  useApp.setState({ settings: { voiceAssistant: { enabled: true, wakeWord: true }, voice: {} } as never });
  setMicFactory(async (opts) => {
    mic = opts;
    return { running: () => true, close: () => void closed++ };
  });
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string, init: RequestInit) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      const args = JSON.parse(String(init.body)) as Record<string, unknown>;
      if (command === "va_wake_status") return Promise.resolve(new Response(JSON.stringify(LISTENING)));
      return new Promise<Response>((resolve) => audioRequests.push({ args, resolve }));
    }),
  );
});

afterAll(() => {
  setMicFactory(null);
  configureServer(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const ok = (body: unknown) => new Response(JSON.stringify(body));
/** A quarter second of audio at 16 kHz (the fake microphone's rate), all `value`. */
const hear = (value: number, samples = 4_000) => mic!.onAudio(new Float32Array(samples).fill(value), 16_000);

describe("the wake phrase in the browser", () => {
  it("sends one request at a time, in order, and drops a backlog beyond 20 s", async () => {
    await serverInvoke("va_wake_status");
    await vi.waitFor(() => expect(mic).not.toBeNull());
    await vi.advanceTimersByTimeAsync(0);

    hear(0.1);
    await vi.advanceTimersByTimeAsync(250);
    expect(audioRequests).toHaveLength(1);
    // The server is slow: a second of audio collects meanwhile, nothing more is sent.
    for (let i = 0; i < 4; i++) {
      hear(0.2);
      await vi.advanceTimersByTimeAsync(250);
    }
    expect(audioRequests).toHaveLength(1);
    audioRequests[0].resolve(ok({ listening: true, heard: false }));
    await vi.advanceTimersByTimeAsync(250);
    expect(audioRequests).toHaveLength(2);
    const second = fromPcm16Base64(String(audioRequests[1].args.pcm));
    expect(second.length).toBe(16_000);
    expect(second[0]).toBeCloseTo(0.2, 3);

    // Half a minute while the server hangs: only the last 20 s are sent.
    hear(0.3, 16_000 * 10);
    hear(0.4, 16_000 * 20);
    audioRequests[1].resolve(ok({ listening: true, heard: false }));
    await vi.advanceTimersByTimeAsync(250);
    expect(audioRequests).toHaveLength(3);
    const third = fromPcm16Base64(String(audioRequests[2].args.pcm));
    expect(third.length).toBe(16_000 * 20);
    expect(third[0]).toBeCloseTo(0.4, 3);
  });

  it("shows the server's refusal instead of listening, and tries again later", async () => {
    audioRequests[2].resolve(
      new Response(JSON.stringify({ error: "Too many browsers are listening for the wake phrase." }), { status: 400 }),
    );
    await vi.advanceTimersByTimeAsync(0);
    expect(closed).toBe(1);
    const status = await serverInvoke<{ state: string; message: string | null }>("va_wake_status");
    expect(status).toMatchObject({ state: "error", message: "Too many browsers are listening for the wake phrase." });

    mic = null;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(mic).not.toBeNull();
  });

  it("says that the microphone was unplugged, and opens one again later", async () => {
    await vi.advanceTimersByTimeAsync(0);
    closed = 0;
    const unplugged = mic!;
    mic = null;
    unplugged.onEnded!();
    expect(closed).toBe(1);
    const status = await serverInvoke<{ state: string; message: string | null }>("va_wake_status");
    expect(status).toMatchObject({ state: "error", message: "The microphone stopped working." });
    expect(mic).toBeNull();

    await vi.advanceTimersByTimeAsync(10_000);
    expect(mic).not.toBeNull();
    expect((await serverInvoke<{ state: string }>("va_wake_status")).state).toBe("listening");
  });
});
