// Voice in the browser, for the desktop UI served by kvistcode-server: the microphone and the
// speakers are this browser's (getUserMedia, Web Audio; HTTPS or localhost only), the speech
// model and the assistant's session are the server's.
//   dictation       records here, sends 16 kHz audio in pieces (voice_audio), the server transcribes
//   Talk to Kvistcode  the server runs the session (key, tools, cost) and relays audio (va_audio)
//   wake phrase     listens here, the server's detector decides (va_wake_audio)
// The window's voice events (api.ts listens on the in-page voice bus outside Tauri) come from the
// server's `window_event`s and from here.

import { toast } from "sonner";
import { useApp } from "@/store/app";
import { host } from "../../host";
import type { VoiceTranscript, WakeStatus } from "../../types";
import { emitVoiceBus, setVaRelaying } from "../../voiceBus";
import { browserCommand, onWindowEvent, serverConfig, serverInvoke } from "../transport";
import {
  ASSISTANT_RATE,
  Collector,
  deviceIdFor,
  fromPcm16Base64,
  inputDevices,
  mergeWakeStatus,
  meterLevel,
  micError,
  Resampler,
  SPEECH_RATE,
  toPcm16Base64,
  VOICE_NEEDS_HTTPS,
  voiceAllowedHere,
  type WakeMic,
} from "../voiceAudio";

// ---- the microphone ------------------------------------------------------------------

export interface Mic {
  /** Whether audio flows (false until the page is clicked when the browser holds it back). */
  running(): boolean;
  close(): void;
}

export interface MicOptions {
  /** The microphone's name as saved in Settings > Voice (null: the default one). */
  deviceName: string | null;
  /** Mono samples at the microphone's rate, as they come. */
  onAudio: (samples: Float32Array, rate: number) => void;
  /** The microphone went away (unplugged, permission revoked) while open. */
  onEnded?: () => void;
}

export type MicFactory = (opts: MicOptions) => Promise<Mic>;

/** getUserMedia + a ScriptProcessor (an AudioWorklet would need a script URL the CSP forbids). */
const openBrowserMic: MicFactory = async ({ deviceName, onAudio, onEnded }) => {
  if (!voiceAllowedHere() || !navigator.mediaDevices?.getUserMedia) throw VOICE_NEEDS_HTTPS;
  const constraints = (deviceId?: string): MediaStreamConstraints => ({
    audio: {
      ...(deviceId ? { deviceId: { exact: deviceId } } : {}),
      channelCount: 1,
      echoCancellation: true,
      noiseSuppression: true,
      autoGainControl: true,
    },
  });
  let deviceId: string | undefined;
  if (deviceName) deviceId = deviceIdFor(await navigator.mediaDevices.enumerateDevices(), deviceName);
  let stream: MediaStream;
  try {
    stream = await navigator.mediaDevices.getUserMedia(constraints(deviceId));
  } catch (e) {
    throw micError(e);
  }
  const ctx = new AudioContext();
  const source = ctx.createMediaStreamSource(stream);
  const processor = ctx.createScriptProcessor(4096, 1, 1);
  const mute = ctx.createGain();
  mute.gain.value = 0;
  processor.onaudioprocess = (e) => onAudio(new Float32Array(e.inputBuffer.getChannelData(0)), ctx.sampleRate);
  source.connect(processor);
  processor.connect(mute);
  mute.connect(ctx.destination);
  void ctx.resume().catch(() => {});
  let closed = false;
  for (const t of stream.getTracks()) t.onended = () => !closed && onEnded?.();
  return {
    running: () => ctx.state === "running",
    close() {
      if (closed) return;
      closed = true;
      processor.onaudioprocess = null;
      for (const t of stream.getTracks()) t.stop();
      source.disconnect();
      processor.disconnect();
      void ctx.close().catch(() => {});
    },
  };
};

let openMic: MicFactory = openBrowserMic;

/** Tests: record from a fake microphone. */
export function setMicFactory(factory: MicFactory | null) {
  openMic = factory ?? openBrowserMic;
}

/** The microphone picked in Settings > Voice (by name; this browser's microphones). */
const deviceName = (): string | null => useApp.getState().settings?.voice.inputDevice ?? null;

/** A command this file answers in the browser, sent on to the server itself. */
async function server<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  const c = serverConfig();
  if (!c) throw "Can't reach the Kvistcode server.";
  let res: Response;
  try {
    res = await fetch(`/api/invoke/${encodeURIComponent(command)}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${c.token}`, Accept: "application/json", "Content-Type": "application/json" },
      body: JSON.stringify(args),
      cache: "no-store",
      credentials: "omit",
    });
  } catch {
    throw "Can't reach the Kvistcode server.";
  }
  const text = await res.text().catch(() => "");
  if (!res.ok) {
    let message = `Request failed (${res.status})`;
    try {
      const v = JSON.parse(text) as { error?: unknown };
      if (typeof v.error === "string") message = v.error;
    } catch {
      // not JSON
    }
    throw message;
  }
  return (text ? JSON.parse(text) : null) as T;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// ---- dictation -----------------------------------------------------------------------

/** Audio is sent about once a second while recording. */
const SEND_EVERY_MS = 1000;
const LEVEL_EVERY_MS = 60;

interface Recording {
  id: string;
  mic: Mic | null;
  resampler: Resampler | null;
  audio: Collector;
  peak: number;
  started: number;
  maxMs: number;
  timers: ReturnType<typeof setInterval>[];
  /** The pieces sent so far, in order. */
  sending: Promise<void>;
  failed: string | null;
}

let recording: Recording | null = null;

function sendPiece(rec: Recording) {
  if (!rec.audio.size) return;
  const pcm = toPcm16Base64(rec.audio.take());
  rec.sending = rec.sending.then(() =>
    serverInvoke("voice_audio", { id: rec.id, pcm }).then(
      () => {},
      (e) => {
        rec.failed = typeof e === "string" ? e : String(e);
      },
    ),
  );
}

function endRecording(rec: Recording) {
  for (const t of rec.timers) clearInterval(t);
  rec.mic?.close();
  rec.mic = null;
  if (recording === rec) recording = null;
}

export async function startDictation(): Promise<void> {
  if (!voiceAllowedHere()) throw VOICE_NEEDS_HTTPS;
  if (recording) throw "Already recording";
  const status = await serverInvoke<{ maxRecordingSecs: number }>("voice_status").catch(() => null);
  const { id } = await server<{ id: string }>("voice_start");
  const rec: Recording = {
    id,
    mic: null,
    resampler: null,
    audio: new Collector(),
    peak: 0,
    started: Date.now(),
    maxMs: (status?.maxRecordingSecs ?? 300) * 1000,
    timers: [],
    sending: Promise.resolve(),
    failed: null,
  };
  recording = rec;
  try {
    rec.mic = await openMic({
      deviceName: deviceName(),
      onAudio: (samples, rate) => {
        if (recording !== rec) return;
        if (!rec.resampler || rec.resampler.from !== rate) rec.resampler = new Resampler(rate, SPEECH_RATE);
        rec.peak = Math.max(rec.peak, meterLevel(samples));
        rec.audio.push(rec.resampler.process(samples));
      },
      onEnded: () => {
        if (recording !== rec) return;
        // Unplugged mid-recording: end it and say so (the window would show "recording" forever).
        endRecording(rec);
        void server("voice_cancel", { id }).catch(() => {});
        emitVoiceBus("voice-error", "The microphone stopped working.");
      },
    });
  } catch (e) {
    endRecording(rec);
    void server("voice_cancel", { id }).catch(() => {});
    throw micError(e);
  }
  if (recording !== rec) {
    // Cancelled while the microphone was opening.
    endRecording(rec);
    throw "Recording cancelled";
  }
  rec.started = Date.now();
  rec.timers.push(
    setInterval(() => {
      const elapsedMs = Date.now() - rec.started;
      emitVoiceBus("voice-level", { level: rec.peak, elapsedMs });
      rec.peak = 0;
      if (elapsedMs >= rec.maxMs) {
        // Hit the maximum: the window stops and transcribes what was recorded.
        for (const t of rec.timers) clearInterval(t);
        rec.timers = [];
        emitVoiceBus("voice-limit");
      }
    }, LEVEL_EVERY_MS),
    setInterval(() => sendPiece(rec), SEND_EVERY_MS),
  );
}

export async function stopDictation(): Promise<VoiceTranscript> {
  const rec = recording;
  if (!rec) return { text: "", autoSend: false };
  endRecording(rec);
  await rec.sending;
  if (rec.failed) {
    void server("voice_cancel", { id: rec.id }).catch(() => {});
    throw rec.failed;
  }
  const rest = rec.audio.take();
  return server<VoiceTranscript>("voice_stop", { id: rec.id, pcm: rest.length ? toPcm16Base64(rest) : null });
}

export async function cancelDictation(): Promise<void> {
  const rec = recording;
  if (!rec) return;
  endRecording(rec);
  await server("voice_cancel", { id: rec.id }).catch(() => {});
}

export function isDictating(): boolean {
  return recording !== null;
}

// ---- Talk to Kvistcode -----------------------------------------------------------------

/** How often the relay is polled: mic audio up, the assistant's voice down. */
const RELAY_EVERY_MS = 100;
/** Polls while muted (nothing to send or play). */
const RELAY_IDLE_MS = 500;
/** The connection may drop for this long before the session is given up here. */
const RELAY_GIVE_UP_MS = 10_000;

interface RelayAnswer {
  active: boolean;
  mic?: boolean;
  flush?: boolean;
  pcm?: string;
}

/** Plays the assistant's voice: chunks scheduled back to back on one AudioContext. */
class Player {
  private ctx: AudioContext | null = null;
  private until = 0;
  private sources = new Set<AudioBufferSourceNode>();

  constructor() {
    try {
      this.ctx = new AudioContext();
      void this.ctx.resume().catch(() => {});
    } catch {
      this.ctx = null;
    }
  }

  play(samples: Float32Array) {
    const ctx = this.ctx;
    if (!ctx || !samples.length) return;
    if (ctx.state === "suspended") void ctx.resume().catch(() => {});
    const buf = ctx.createBuffer(1, samples.length, ASSISTANT_RATE);
    buf.getChannelData(0).set(samples);
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(ctx.destination);
    // A small lead so network jitter doesn't cut words.
    const at = Math.max(ctx.currentTime + 0.08, this.until);
    src.start(at);
    this.until = at + buf.duration;
    this.sources.add(src);
    src.onended = () => this.sources.delete(src);
  }

  /** The user talked over the assistant: drop what hasn't been played. */
  flush() {
    for (const s of this.sources) {
      try {
        s.stop();
      } catch {
        // already ended
      }
    }
    this.sources.clear();
    this.until = 0;
  }

  close() {
    this.flush();
    void this.ctx?.close().catch(() => {});
    this.ctx = null;
  }
}

let relaySession: string | null = null;

/** Whether this browser's microphone is the assistant's right now. */
let assistantHasMic = false;

async function runRelay(session: string) {
  relaySession = session;
  setVaRelaying(true);
  const player = new Player();
  const up = new Collector();
  let resampler: Resampler | null = null;
  let mic: Mic | null = null;
  let opening = false;
  let micFailed = false;
  let failingSince: number | null = null;
  const closeMic = () => {
    mic?.close();
    mic = null;
    assistantHasMic = false;
    up.take();
    wake.refresh();
  };
  try {
    while (relaySession === session && !micFailed) {
      const started = Date.now();
      const pcm = up.size ? toPcm16Base64(up.take()) : null;
      let answer: RelayAnswer;
      try {
        answer = await serverInvoke<RelayAnswer>("va_audio", { session, pcm });
        failingSince = null;
      } catch {
        failingSince ??= Date.now();
        if (Date.now() - failingSince > RELAY_GIVE_UP_MS) break;
        await sleep(1000);
        continue;
      }
      if (!answer.active) break;
      if (answer.flush) player.flush();
      if (answer.pcm) player.play(fromPcm16Base64(answer.pcm));
      if (answer.mic && !mic && !opening) {
        opening = true;
        assistantHasMic = true;
        wake.refresh();
        openMic({
          deviceName: deviceName(),
          onAudio: (samples, rate) => {
            if (!resampler || resampler.from !== rate) resampler = new Resampler(rate, ASSISTANT_RATE);
            up.push(resampler.process(samples));
          },
          // Unplugged: the next poll opens another microphone, or says there is none.
          onEnded: closeMic,
        }).then(
          (m) => {
            opening = false;
            if (relaySession === session) mic = m;
            else m.close();
          },
          (e) => {
            opening = false;
            // The session was closed meanwhile.
            if (relaySession !== session) return;
            micFailed = true;
            // A toast: the panel closes with the session.
            toast.error("The voice assistant can't use the microphone", { description: micError(e) });
            void serverInvoke("va_stop").catch(() => {});
          },
        );
      } else if (!answer.mic && mic) {
        closeMic();
      }
      const wait = (answer.mic ? RELAY_EVERY_MS : RELAY_IDLE_MS) - (Date.now() - started);
      if (wait > 0) await sleep(wait);
    }
  } finally {
    if (relaySession === session) {
      relaySession = null;
      setVaRelaying(false);
    }
    closeMic();
    player.close();
  }
}

export async function startAssistant(args: Record<string, unknown>): Promise<void> {
  if (!voiceAllowedHere()) throw VOICE_NEEDS_HTTPS;
  const { session } = await server<{ session: string }>("va_start", args);
  void runRelay(session);
}

// ---- the wake phrase -----------------------------------------------------------------

const WAKE_SEND_EVERY_MS = 250;
const WAKE_REFRESH_MS = 15_000;
const WAKE_MIC_RETRY_MS = 10_000;
/** Audio kept while the server is busy hearing earlier audio; older audio is dropped (as the
 * desktop app's listener does). */
const WAKE_MAX_BACKLOG = SPEECH_RATE * 20;

/** A name for this tab, so the server keeps one detector per listening browser. */
const listenerId =
  typeof crypto !== "undefined" && "randomUUID" in crypto ? crypto.randomUUID() : String(Math.random());

/** The wake phrase is on in settings (the status is only polled then). */
function wakeOn(): boolean {
  const va = useApp.getState().settings?.voiceAssistant;
  return !!va?.enabled && !!va.wakeWord;
}

const pageVisible = () => typeof document === "undefined" || !document.hidden;

/** The page is going away (reload, close): the server frees this tab's place at once instead
 * of waiting for it to go quiet. Sent with `keepalive` so it leaves with the page. */
function leaveWake() {
  const c = serverConfig();
  if (!c) return;
  void fetch(`/api/invoke/va_wake_audio`, {
    method: "POST",
    headers: { Authorization: `Bearer ${c.token}`, Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify({ listener: listenerId, stop: true }),
    cache: "no-store",
    credentials: "omit",
    keepalive: true,
  }).catch(() => {});
}

const wake = {
  server: { state: "off", phrase: "", model: null, message: null } as WakeStatus,
  mic: { kind: "off" } as WakeMic,
  shown: "",
  open: null as Mic | null,
  retryAt: 0,
  timer: null as ReturnType<typeof setInterval> | null,
  started: false,

  status(): WakeStatus {
    const mic: WakeMic = isDictating() ? { kind: "dictating" } : this.mic;
    return mergeWakeStatus(this.server, mic, voiceAllowedHere());
  },

  /** Tells the window when what it shows changed. */
  publish() {
    const status = this.status();
    const key = JSON.stringify(status);
    if (key !== this.shown) {
      this.shown = key;
      emitVoiceBus("va-wake-status", status);
    }
  },

  setServer(status: WakeStatus) {
    this.server = status;
    this.refresh();
  },

  /** Opens or closes the microphone to match the server's status and this tab. */
  refresh() {
    const want = this.server.state === "listening" && voiceAllowedHere() && !isDictating() && !assistantHasMic;
    if (!want) {
      this.closeMic(this.mic.kind === "error" ? this.mic : { kind: "off" });
    } else if (!this.open && this.mic.kind !== "opening" && Date.now() >= this.retryAt) {
      void this.openMic();
    }
    this.publish();
  },

  closeMic(next: WakeMic) {
    this.open?.close();
    this.open = null;
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    this.mic = next;
  },

  /** Shows `message` instead of "Listening"; tried again in a while. */
  fail(message: string) {
    this.closeMic({ kind: "error", message });
    this.retryAt = Date.now() + WAKE_MIC_RETRY_MS;
    setTimeout(() => this.refresh(), WAKE_MIC_RETRY_MS);
    this.publish();
  },

  async openMic() {
    this.mic = { kind: "opening" };
    this.publish();
    const audio = new Collector();
    let resampler: Resampler | null = null;
    try {
      const m = await openMic({
        deviceName: deviceName(),
        onAudio: (samples, rate) => {
          if (!resampler || resampler.from !== rate) resampler = new Resampler(rate, SPEECH_RATE);
          audio.push(resampler.process(samples));
          audio.keepLast(WAKE_MAX_BACKLOG);
        },
        onEnded: () => {
          if (this.open) this.fail("The microphone stopped working.");
        },
      });
      if (this.mic.kind !== "opening") {
        m.close();
        return;
      }
      this.open = m;
      this.mic = m.running() ? { kind: "listening" } : { kind: "needsClick" };
      if (!m.running()) waitForClick();
      // One request at a time: the audio reaches the server in order, and a slow server
      // doesn't take up the browser's connections.
      let sending = false;
      this.timer = setInterval(() => {
        if (this.open !== m) return;
        if (this.mic.kind === "needsClick" && m.running()) {
          this.mic = { kind: "listening" };
          this.publish();
        }
        if (sending || !audio.size) return;
        const pcm = toPcm16Base64(audio.take());
        sending = true;
        serverInvoke<{ heard: boolean; woke?: boolean; request?: string | null }>("va_wake_audio", {
          listener: listenerId,
          pcm,
        })
          .then(
            (r) => {
              // A paused session was woken by the server; else the window starts one.
              if (r.heard && !r.woke) emitVoiceBus("va-wake", { request: r.request ?? null });
            },
            (e) => {
              // Too many browsers listening, or the model won't load.
              if (this.open === m) this.fail(typeof e === "string" ? e : String(e));
            },
          )
          .finally(() => {
            sending = false;
          });
      }, WAKE_SEND_EVERY_MS);
    } catch (e) {
      this.mic = { kind: "error", message: micError(e) };
      this.retryAt = Date.now() + WAKE_MIC_RETRY_MS;
    }
    this.publish();
  },

  /** Follows the server's status (it changes with settings, models and the assistant): polled
   * only while the wake phrase is on and this tab is shown. */
  start() {
    if (this.started) return;
    this.started = true;
    const poll = () => {
      server<WakeStatus>("va_wake_status").then(
        (s) => this.setServer(s),
        () => {},
      );
    };
    let polling: ReturnType<typeof setInterval> | null = null;
    const follow = () => {
      const want = wakeOn() && pageVisible();
      if (want && !polling) polling = setInterval(poll, WAKE_REFRESH_MS);
      else if (!want && polling) {
        clearInterval(polling);
        polling = null;
      }
    };
    if (wakeOn()) poll();
    follow();
    // Turning it on or off, or another microphone, shows at once.
    useApp.subscribe((s, prev) => {
      if (s.settings?.voiceAssistant !== prev.settings?.voiceAssistant || s.settings?.voice !== prev.settings?.voice) {
        poll();
        follow();
      }
    });
    if (typeof document !== "undefined")
      document.addEventListener("visibilitychange", () => {
        follow();
        // Shown again: catch up at once.
        if (polling) poll();
      });
    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", () => {
        if (!this.open) return;
        this.closeMic({ kind: "off" });
        leaveWake();
      });
      // Back from the browser's page cache.
      window.addEventListener("pageshow", (e) => {
        if ((e as PageTransitionEvent).persisted) this.refresh();
      });
    }
  },
};

/** The browser starts audio only after the page was clicked once (its autoplay rule). */
function waitForClick() {
  const resume = () => {
    window.removeEventListener("pointerdown", resume, true);
    window.removeEventListener("keydown", resume, true);
    // Re-opening inside the click lets the new AudioContext run.
    wake.closeMic({ kind: "off" });
    wake.refresh();
  };
  window.addEventListener("pointerdown", resume, true);
  window.addEventListener("keydown", resume, true);
}

export async function wakeStatus(): Promise<WakeStatus> {
  wake.start();
  wake.setServer(await server<WakeStatus>("va_wake_status"));
  return wake.status();
}

// ---- wiring ----------------------------------------------------------------------------

browserCommand("voice_list_devices", async () => {
  if (!voiceAllowedHere() || !navigator.mediaDevices?.enumerateDevices) throw VOICE_NEEDS_HTTPS;
  let devices = await navigator.mediaDevices.enumerateDevices();
  // Names are only there once the page may use the microphone: ask once, then list again.
  if (devices.some((d) => d.kind === "audioinput" && !d.label)) {
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      for (const t of stream.getTracks()) t.stop();
      devices = await navigator.mediaDevices.enumerateDevices();
    } catch (e) {
      throw micError(e);
    }
  }
  return inputDevices(devices);
});

browserCommand("voice_start", async () => {
  await startDictation();
  wake.refresh();
});
browserCommand("voice_stop", async () => {
  try {
    return await stopDictation();
  } finally {
    wake.refresh();
  }
});
browserCommand("voice_cancel", async () => {
  await cancelDictation();
  wake.refresh();
});
browserCommand("va_start", (args) => startAssistant(args));
browserCommand("va_wake_status", () => wakeStatus());

if (host === "server") {
  // Listens for the wake phrase from the start, as the desktop app does (once paired).
  wake.start();
  // The server's window events, to where api.ts listens for them outside Tauri.
  onWindowEvent("va-event", (p) => emitVoiceBus("va-event", p));
  onWindowEvent("voice-download", (p) => emitVoiceBus("voice-download", p));
  onWindowEvent("va-wake-status", (p) => wake.setServer(p as WakeStatus));
}
