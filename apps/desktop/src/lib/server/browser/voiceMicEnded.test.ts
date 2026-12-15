// The browser's microphone going away mid-dictation (unplugged) ends the recording and says so.
import { afterEach, expect, it, vi } from "vitest";
import { onVoiceBus } from "@/lib/voiceBus";
import { configureServer, serverInvoke } from "../transport";
import { isDictating, setMicFactory, type MicOptions } from "./voice";

afterEach(() => {
  setMicFactory(null);
  configureServer(null);
  vi.unstubAllGlobals();
});

it("ends the recording and reports it when the microphone goes away", async () => {
  const sent: string[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      sent.push(command);
      const reply = command === "voice_start" ? { id: "rec-9" } : command === "voice_status" ? { maxRecordingSecs: 60 } : null;
      return new Response(JSON.stringify(reply), { status: 200 });
    }),
  );
  const commands = Object.fromEntries(["voice_status", "voice_start", "voice_stop", "voice_cancel", "voice_audio"].map((c) => [c, "phone"]));
  configureServer({ token: "tok", level: "phone", commands } as never);
  let mic: MicOptions | null = null;
  let closed = 0;
  setMicFactory(async (opts) => {
    mic = opts;
    return { running: () => true, close: () => void closed++ };
  });
  const errors: string[] = [];
  const off = onVoiceBus<string>("voice-error", (m) => errors.push(m));
  await serverInvoke("voice_start");
  expect(isDictating()).toBe(true);
  mic!.onEnded!();
  off();
  expect(isDictating()).toBe(false);
  expect(closed).toBe(1);
  expect(errors).toEqual(["The microphone stopped working."]);
  await vi.waitFor(() => expect(sent).toContain("voice_cancel"));
});
