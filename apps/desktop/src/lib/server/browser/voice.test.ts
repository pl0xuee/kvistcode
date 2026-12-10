// Dictation in the browser on kvistcode-server: the microphone is this browser's, the audio goes
// to the server at 16 kHz and the text comes back from it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { configureServer, serverInvoke } from "../transport";
import { fromPcm16Base64 } from "../voiceAudio";
import { isDictating, setMicFactory, type MicOptions } from "./voice";

interface Sent {
  command: string;
  args: Record<string, unknown>;
}

let sent: Sent[] = [];
let mic: MicOptions | null = null;
let closed = 0;

function fakeServer(replies: Record<string, unknown>) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      const args = JSON.parse(String(init.body)) as Record<string, unknown>;
      expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok");
      sent.push({ command, args });
      const reply = replies[command];
      if (reply instanceof Error) return new Response(JSON.stringify({ error: reply.message }), { status: 400 });
      return new Response(JSON.stringify(reply ?? null), { status: 200 });
    }),
  );
}

beforeEach(() => {
  sent = [];
  mic = null;
  closed = 0;
  configureServer({
    token: "tok",
    level: "phone",
    commands: {
      voice_status: "phone",
      voice_start: "phone",
      voice_stop: "phone",
      voice_cancel: "phone",
      voice_audio: "phone",
    },
  });
  setMicFactory(async (opts) => {
    mic = opts;
    return { running: () => true, close: () => void closed++ };
  });
});

afterEach(async () => {
  await serverInvoke("voice_cancel").catch(() => {});
  setMicFactory(null);
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("dictation in the browser", () => {
  it("records here, sends 16 kHz audio and gets the server's text", async () => {
    fakeServer({
      voice_status: { maxRecordingSecs: 60 },
      voice_start: { id: "rec-1" },
      voice_stop: { text: "hello from the server", autoSend: false },
    });
    await serverInvoke("voice_start");
    expect(isDictating()).toBe(true);
    expect(mic).not.toBeNull();
    // Half a second at 48 kHz, in two blocks.
    mic!.onAudio(new Float32Array(12_000).fill(0.5), 48_000);
    mic!.onAudio(new Float32Array(12_000).fill(-0.5), 48_000);
    const transcript = await serverInvoke("voice_stop");
    expect(transcript).toEqual({ text: "hello from the server", autoSend: false });
    expect(isDictating()).toBe(false);
    expect(closed).toBe(1);
    const stop = sent.find((s) => s.command === "voice_stop")!;
    expect(stop.args.id).toBe("rec-1");
    const pcm = fromPcm16Base64(String(stop.args.pcm));
    expect(pcm.length).toBe(8000);
    expect(pcm[0]).toBeCloseTo(0.5, 3);
    expect(pcm[7999]).toBeCloseTo(-0.5, 3);
  });

  it("tells the server when the recording is cancelled", async () => {
    fakeServer({ voice_status: { maxRecordingSecs: 60 }, voice_start: { id: "rec-2" } });
    await serverInvoke("voice_start");
    await serverInvoke("voice_cancel");
    expect(isDictating()).toBe(false);
    expect(closed).toBe(1);
    expect(sent.at(-1)).toEqual({ command: "voice_cancel", args: { id: "rec-2" } });
  });

  it("gives back the recording when the microphone can't open", async () => {
    fakeServer({ voice_status: { maxRecordingSecs: 60 }, voice_start: { id: "rec-3" } });
    setMicFactory(async () => {
      throw { name: "NotAllowedError" };
    });
    await expect(serverInvoke("voice_start")).rejects.toMatch(/didn't allow the microphone/);
    expect(isDictating()).toBe(false);
    await vi.waitFor(() => expect(sent.at(-1)).toEqual({ command: "voice_cancel", args: { id: "rec-3" } }));
  });

  it("shows the server's refusal", async () => {
    fakeServer({ voice_start: new Error("Download the speech model first") });
    await expect(serverInvoke("voice_start")).rejects.toBe("Download the speech model first");
    expect(isDictating()).toBe(false);
    expect(mic).toBeNull();
  });
});
