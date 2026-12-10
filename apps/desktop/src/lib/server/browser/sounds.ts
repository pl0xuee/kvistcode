// Alert sounds, played by the page (the server has no speakers you can hear): Kvistcode's own
// sounds come with the page (sounds/<pack>/<reason>.wav, copied there by `npm run build:web`); a
// custom sound is a file on the server, read once through `sound_file` (audio files only).

import { useApp } from "@/store/app";
import type { AttentionReason, SoundSettings } from "@/lib/types";
import { builtinSound, RepeatFilter } from "../alerts";
import { browserCommand, callServer, onServerReady } from "../transport";

let ctx: AudioContext | null = null;
const clips = new Map<string, Promise<AudioBuffer | null>>();
const repeats = new RepeatFilter();

function audio(): AudioContext | null {
  if (ctx) return ctx;
  const Ctor = typeof window === "undefined" ? undefined : (window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext);
  if (!Ctor) return null;
  ctx = new Ctor();
  return ctx;
}

// Browsers keep a page silent until the user has clicked or typed in it once.
onServerReady(() => {
  if (typeof window === "undefined") return;
  const unlock = () => {
    void audio()?.resume().catch(() => {});
    window.removeEventListener("pointerdown", unlock, true);
    window.removeEventListener("keydown", unlock, true);
  };
  window.addEventListener("pointerdown", unlock, true);
  window.addEventListener("keydown", unlock, true);
});

function decode(bytes: ArrayBuffer): Promise<AudioBuffer | null> {
  const a = audio();
  if (!a) return Promise.resolve(null);
  return a.decodeAudioData(bytes).catch(() => null);
}

function base64Bytes(b64: string): ArrayBuffer {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
}

function builtin(s: SoundSettings, reason: AttentionReason): Promise<AudioBuffer | null> {
  const path = builtinSound(s.pack, reason);
  let p = clips.get(path);
  if (!p) {
    p = fetch(`${import.meta.env.BASE_URL}${path}`, { cache: "force-cache", credentials: "omit" })
      .then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(String(r.status)))))
      .then(decode)
      .catch(() => null);
    // A failed fetch (offline) is tried again next time.
    void p.then((b) => b ?? clips.delete(path));
    clips.set(path, p);
  }
  return p;
}

function customPath(s: SoundSettings, reason: AttentionReason): string | null {
  const v = reason === "permission" ? s.customPermission : reason === "done" ? s.customDone : s.customError;
  return v?.trim() || null;
}

function custom(path: string, reason: AttentionReason): Promise<AudioBuffer | null> {
  const key = `custom:${reason}:${path}`;
  let p = clips.get(key);
  if (!p) {
    p = callServer<{ data: string } | null>("sound_file", { reason })
      .then((f) => (f ? decode(base64Bytes(f.data)) : null))
      .catch(() => null);
    void p.then((b) => b ?? clips.delete(key));
    clips.set(key, p);
  }
  return p;
}

/** A custom sound changed (a new file uploaded under the same name): read it again next time. */
export function forgetCustomSound(reason: AttentionReason) {
  for (const key of [...clips.keys()]) if (key.startsWith(`custom:${reason}:`)) clips.delete(key);
}

/** Plays the sound for `reason` at `scale` times the configured volume (custom file first, else Kvistcode's). */
export async function playSound(reason: AttentionReason, scale = 1): Promise<void> {
  const s = useApp.getState().settings?.sounds;
  const a = audio();
  if (!s || !a) return;
  const path = customPath(s, reason);
  if (!repeats.allow(`${reason}|${s.pack}|${path ?? ""}`, Date.now())) return;
  const buffer = (path ? await custom(path, reason) : null) ?? (await builtin(s, reason));
  if (!buffer) return;
  if (a.state === "suspended") await a.resume().catch(() => {});
  const source = a.createBufferSource();
  source.buffer = buffer;
  const gain = a.createGain();
  gain.gain.value = Math.max(0, Math.min(1, s.volume * scale));
  source.connect(gain).connect(a.destination);
  source.start();
}

// Settings → "Preview": plays even during quiet hours, like the desktop app.
browserCommand("preview_sound", async (args) => {
  const reason = args.reason as AttentionReason;
  if (reason !== "permission" && reason !== "done" && reason !== "error") throw "Unknown sound.";
  await playSound(reason);
});
