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
import { emitVoiceBus, onVoiceBus, setVaRelaying, type VaRelayEvent } from "../../voiceBus";
import {
  browserCommand,
  callServer,
  onServerReady,
  onServerResync,
  onWindowEvent,
  serverConfig,
  serverInvoke,
} from "../transport";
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
  /** Called inside a click, which lets a held-back microphone run. */
  resume?(): void;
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
    resume: () => void ctx.resume().catch(() => {}),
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
async function server<T>(command: string, args: Record<string, unknown> = {}, signal?: AbortSignal): Promise<T> {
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
      signal,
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

/** Gives `run` up after `ms` (a request on a connection that died may never be answered). */
async function within<T>(ms: number, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      reject("The Kvistcode server didn't answer in time.");
      abort.abort();
    }, ms);
  });
  try {
    return await Promise.race([run(abort.signal), late]);
  } finally {
    clearTimeout(timer);
  }
}

const serverWithin = <T>(ms: number, command: string, args: Record<string, unknown> = {}): Promise<T> =>
  within(ms, (signal) => server<T>(command, args, signal));

/**
 * Waits between requests that carry audio. A page in the background gets its timers late (once a
 * second or less), but the microphone keeps delivering, so each block of audio moves the wait along too.
 */
class Pacer {
  private due = 0;
  private done: (() => void) | null = null;

  wait(ms: number): Promise<void> {
    if (ms <= 0) return Promise.resolve();
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.done?.(), ms);
      this.due = Date.now() + ms;
      this.done = () => {
        clearTimeout(timer);
        this.done = null;
        resolve();
      };
    });
  }

  /** Audio arrived: go on if it is (nearly) time. */
  tick() {
    if (Date.now() >= this.due - 20) this.done?.();
  }

  /** Go on now. */
  now() {
    this.done?.();
  }
}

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
/** After a start, an unmute or a wake phrase it is polled fast for this long, to open the microphone at once. */
const RELAY_EAGER_MS = 3000;
/** The connection may drop for this long before the session is given up here. */
const RELAY_GIVE_UP_MS = 10_000;
/** A request that isn't answered in this time is sent again (the server answers a repeat the same). */
const RELAY_TIMEOUT_MS = 4000;
const RELAY_RETRY_MS = 500;
/** Starting a session, or taking one over, is given up after this long. */
const JOIN_TIMEOUT_MS = 15_000;
/** Ending is tried for this long after the server's last answer: by then it has given the session up itself
 * (15 s without a poll), and a later try could end somebody's next one. */
const STOP_TRY_MS = 14_000;
/** A mute that didn't reach the server is sent again this often. */
const MUTE_RETRY_MS = 1000;
/** Microphone audio kept while the server doesn't answer. */
const RELAY_MAX_BACKLOG = ASSISTANT_RATE * 10;
/** Sound held back by the browser for this long: ask for a click. */
const NEEDS_CLICK_MS = 1000;
/** Voice that waited longer than this for a click isn't worth playing any more. */
const STALE_MS = 3000;

interface RelayAnswer {
  active: boolean;
  /** With `active: false`: the session goes on in another window. */
  moved?: boolean;
  mic?: boolean;
  flush?: boolean;
  pcm?: string;
}

/** The voice starts this long after it arrives, so a late poll doesn't leave a gap in a word
 * (audio comes about every 100 ms). Grows when that wasn't enough. */
const LEAD_SECS = 0.25;
const MAX_LEAD_SECS = 0.6;
/** Running dry for less than this is a late poll; longer is the end of a reply. */
const LATE_SECS = 0.4;
/** After the voice ends, what the speakers still give the microphone. */
const ECHO_SECS = 0.3;
const FADE_SECS = 0.01;

/** Plays the assistant's voice: chunks scheduled back to back on one AudioContext, which runs at
 * the voice's own rate. Converting each chunk by itself would click at every seam. */
class Player {
  private ctx: AudioContext | null = null;
  private out: GainNode | null = null;
  /** Only for a browser that refuses the voice's rate: one converter across all chunks. */
  private resampler: Resampler | null = null;
  /** Where the next chunk starts, in whole samples (0: nothing is queued). */
  private next = 0;
  /** When voice that was cut off stopped (seconds). */
  private cutAt = -Infinity;
  private lead = LEAD_SECS;
  private sources = new Set<AudioBufferSourceNode>();

  constructor() {
    try {
      this.ctx = Player.open();
      if (this.ctx.sampleRate !== ASSISTANT_RATE) {
        this.resampler = new Resampler(ASSISTANT_RATE, this.ctx.sampleRate);
      }
      void this.ctx.resume().catch(() => {});
    } catch {
      this.ctx = null;
    }
  }

  private static open(): AudioContext {
    try {
      return new AudioContext({ sampleRate: ASSISTANT_RATE, latencyHint: "balanced" });
    } catch {
      return new AudioContext();
    }
  }

  play(voice: Float32Array) {
    const ctx = this.ctx;
    if (!ctx || !voice.length) return;
    if (ctx.state === "suspended") void ctx.resume().catch(() => {});
    const samples = this.resampler ? this.resampler.process(voice) : voice;
    if (!samples.length) return;
    const rate = ctx.sampleRate;
    const now = ctx.currentTime;
    if (!this.next || this.next < now * rate) {
      if (this.next && now - this.next / rate < LATE_SECS) this.lead = Math.min(MAX_LEAD_SECS, this.lead + 0.1);
      this.next = Math.ceil((now + this.lead) * rate);
    }
    if (!this.out) {
      this.out = ctx.createGain();
      this.out.connect(ctx.destination);
    }
    const buf = ctx.createBuffer(1, samples.length, rate);
    buf.getChannelData(0).set(samples);
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(this.out);
    src.start(this.next / rate);
    this.next += samples.length;
    this.sources.add(src);
    src.onended = () => this.sources.delete(src);
  }

  /** Whether the speakers may still be giving the assistant's voice to the microphone. */
  audible(): boolean {
    const ctx = this.ctx;
    if (!ctx) return false;
    const end = this.next ? this.next / ctx.sampleRate : this.cutAt;
    return ctx.currentTime < end + (ctx.outputLatency || 0) + ECHO_SECS;
  }

  /** How far playback is behind what the server sent. */
  lagMs(): number {
    const ctx = this.ctx;
    if (!ctx || !this.next) return 0;
    return Math.max(0, Math.round((this.next / ctx.sampleRate + (ctx.outputLatency || 0) - ctx.currentTime) * 1000));
  }

  /** The browser holds the sound back until the page is clicked. */
  blocked(): boolean {
    return !!this.ctx && this.ctx.state !== "running" && this.ctx.state !== "closed";
  }

  /** Called inside a click. */
  unblock() {
    if (this.lagMs() > STALE_MS) this.flush();
    void this.ctx?.resume().catch(() => {});
  }

  /** The user talked over the assistant: drop what hasn't been played (faded, a cut clicks). */
  flush() {
    const ctx = this.ctx;
    if (ctx && this.out) {
      const now = ctx.currentTime;
      this.out.gain.setValueAtTime(1, now);
      this.out.gain.linearRampToValueAtTime(0, now + FADE_SECS);
      for (const s of this.sources) {
        try {
          s.stop(now + FADE_SECS);
        } catch {
          // already ended
        }
      }
      if (this.next) this.cutAt = Math.min(this.next / ctx.sampleRate, now);
    }
    this.sources.clear();
    this.out = null;
    this.next = 0;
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

const tell = (e: VaRelayEvent) => emitVoiceBus("va-relay", e);

/** Poll at once, and fast for a moment. */
let relayNow: () => void = () => {};
/** Ends this browser's part at once: microphone, sound and what wasn't sent yet. */
let closeRelay: () => void = () => {};
/** Closes the microphone and stops the voice, but keeps what was said before. */
let shutMic: () => void = () => {};
/** When the server last answered the relay. */
let answeredAt = 0;

/** Muted here, whatever the server believes: "asked" until it answered the mute, "done" until the
 * relay has heard from it after that. From then on its own word (`mic`) counts again. */
let hush: "no" | "asked" | "done" = "no";
/** The latest mute or unmute; the answer to an earlier one changes nothing. */
let muteTurn = 0;
let mutedAt = 0;
let mutesSent = 0;
let muteAgainAt = 0;
/** Mutes and unmutes reach the server in the order they were pressed. */
let muteQueue: Promise<unknown> = Promise.resolve();
/** The session may need a moment to act on a mute it has taken. */
const MUTE_SETTLE_MS = 2000;

/** (A function: the relay's loop would otherwise be taken to know the value.) */
const hushed = (): typeof hush => hush;

function sendMute(muted: boolean): Promise<void> {
  const turn = muteTurn;
  const session = relaySession;
  mutesSent++;
  const sent = muteQueue
    .then(async () => {
      // Meant for a session that is over: not for the next one.
      if (relaySession !== session) return;
      await within(RELAY_TIMEOUT_MS, () => callServer<void>("va_set_muted", { muted }));
      if (turn !== muteTurn) return;
      hush = muted ? "done" : "no";
      mutedAt = Date.now();
    })
    .finally(() => {
      mutesSent--;
      muteAgainAt = Date.now() + MUTE_RETRY_MS;
    });
  muteQueue = sent.catch(() => {});
  return sent;
}

/** Mute is instant here; the server is told, again and again if it can't be reached right now. */
export async function muteAssistant(muted: boolean): Promise<void> {
  if (!relaySession) return callServer<void>("va_set_muted", { muted });
  muteTurn++;
  if (muted) {
    hush = "asked";
    shutMic();
  }
  await sendMute(muted);
}

/** Counts sessions this window joined: ending an earlier one is no longer tried then. */
let joined = 0;

export async function stopAssistant(): Promise<void> {
  if (!relaySession) return callServer<void>("va_stop");
  const until = answeredAt + STOP_TRY_MS;
  const session = joined;
  closeRelay();
  tell({ type: "stopped" });
  for (;;) {
    try {
      return await within(RELAY_TIMEOUT_MS, () => callServer<void>("va_stop"));
    } catch (e) {
      await new Promise((r) => setTimeout(r, RELAY_RETRY_MS));
      if (joined !== session || Date.now() > until) throw e;
    }
  }
}

async function runRelay(session: string) {
  relaySession = session;
  answeredAt = Date.now();
  hush = "no";
  muteTurn++;
  setVaRelaying(true);
  const player = new Player();
  const pacer = new Pacer();
  const up = new Collector();
  let resampler: Resampler | null = null;
  // Heard the wake phrase: already open, with what was said since.
  let held = wake.takeHeld();
  if (held) assistantHasMic = true;
  let mic: Mic | null = null;
  let micDevice: string | null = null;
  let opening = false;
  let micFailed = false;
  let failingSince: number | null = null;
  let eagerUntil = Date.now() + RELAY_EAGER_MS;
  // Requests are numbered: one that failed is sent again as it was, and the server neither hears its
  // audio twice nor loses the voice it answered with.
  let seq = 0;
  let unanswered: Record<string, unknown> | null = null;
  /** The request was made after the server had answered the mute. */
  let afterMute = false;
  let end: "moved" | "closed" | "lost" | null = null;

  const hear = (samples: Float32Array, rate: number) => {
    if (hushed() !== "no" || relaySession !== session) return;
    if (!resampler || resampler.from !== rate) resampler = new Resampler(rate, ASSISTANT_RATE);
    // The server closes the microphone while the assistant talks, but the voice is still
    // playing here for a moment after it thinks it is done.
    const echo = !useApp.getState().settings?.voiceAssistant.headphones && player.audible();
    up.push(resampler.process(echo ? new Float32Array(samples.length) : samples));
    up.keepLast(RELAY_MAX_BACKLOG);
    pacer.tick();
  };
  const shut = () => {
    held?.close();
    held = null;
    mic?.close();
    mic = null;
    // Unless the next session has it already.
    if (!relaySession || relaySession === session) assistantHasMic = false;
    wake.refresh();
  };
  const closeMic = () => {
    up.take();
    shut();
  };

  // Another microphone picked in Settings: the next poll opens it.
  const offSettings = useApp.subscribe(() => {
    if (mic && deviceName() !== micDevice) closeMic();
  });

  const click = holdBack(
    () => player.blocked() || (!!mic && !mic.running()),
    () => {
      player.unblock();
      mic?.resume?.();
      pacer.now();
    },
  );

  relayNow = () => {
    if (relaySession !== session) return;
    eagerUntil = Date.now() + RELAY_EAGER_MS;
    pacer.now();
  };
  shutMic = () => {
    shut();
    player.flush();
  };
  closeRelay = () => {
    if (relaySession !== session) return;
    relaySession = null;
    setVaRelaying(false);
    closeMic();
    player.close();
    pacer.now();
  };

  try {
    while (relaySession === session && !micFailed) {
      const started = Date.now();
      if (!unanswered) {
        unanswered = { session, seq: ++seq, pcm: up.size ? toPcm16Base64(up.take()) : null };
        afterMute = hushed() === "done";
      }
      let answer: RelayAnswer;
      try {
        answer = await serverWithin<RelayAnswer>(RELAY_TIMEOUT_MS, "va_audio", {
          ...unanswered,
          lagMs: player.lagMs(),
        });
        failingSince = null;
        unanswered = null;
      } catch {
        if (relaySession !== session) break;
        failingSince ??= started;
        if (Date.now() - failingSince > RELAY_GIVE_UP_MS) {
          end = "lost";
          break;
        }
        await new Promise((r) => setTimeout(r, RELAY_RETRY_MS));
        continue;
      }
      if (relaySession !== session) break;
      answeredAt = Date.now();
      if (!answer.active) {
        end = answer.moved ? "moved" : "closed";
        break;
      }
      if (answer.flush) player.flush();
      if (answer.pcm) player.play(fromPcm16Base64(answer.pcm));
      if (hushed() === "done" && afterMute && (!answer.mic || started - mutedAt > MUTE_SETTLE_MS)) hush = "no";
      // The mute didn't get through before.
      if (hushed() === "asked" && !mutesSent && Date.now() >= muteAgainAt) void sendMute(true).catch(() => {});
      const wanted = answer.mic && hushed() === "no";
      // Woken by voice while paused: the wake phrase's microphone again.
      if (wanted) held ??= wake.takeHeld();
      if (wanted && held && !mic) {
        assistantHasMic = true;
        mic = held.mic;
        micDevice = held.device;
        held.connect(hear, closeMic);
        held = null;
        wake.refresh();
      } else if (wanted && !mic && !opening) {
        opening = true;
        assistantHasMic = true;
        wake.refresh();
        const device = deviceName();
        openMic({
          deviceName: device,
          onAudio: hear,
          // Unplugged: the next poll opens another microphone, or says there is none.
          onEnded: closeMic,
        }).then(
          (m) => {
            opening = false;
            if (relaySession === session && hushed() === "no") {
              mic = m;
              micDevice = device;
            } else m.close();
          },
          (e) => {
            opening = false;
            // The session was closed meanwhile.
            if (relaySession !== session) return;
            micFailed = true;
            // A toast: the panel may be closed.
            toast.error("The voice assistant can't use the microphone", { description: micError(e) });
            void serverInvoke("va_stop").catch(() => {});
          },
        );
      } else if (!answer.mic && mic) {
        closeMic();
      }
      click.check();
      const eager = answer.mic || Date.now() < eagerUntil;
      await pacer.wait((eager ? RELAY_EVERY_MS : RELAY_IDLE_MS) - (Date.now() - started));
    }
  } finally {
    offSettings();
    click.stop();
    if (relaySession === session) {
      relaySession = null;
      setVaRelaying(false);
    }
    closeMic();
    player.close();
    if (end) tell({ type: end });
  }
}

/** Watches for sound the browser holds back until the page is clicked (after a reload, say): tells the
 * window, and calls `resume` inside the next click or key press. */
function holdBack(blocked: () => boolean, resume: () => void) {
  let since: number | null = null;
  let told = false;
  const listen = (on: boolean) => {
    if (typeof window === "undefined") return;
    for (const type of ["pointerdown", "keydown"]) {
      if (on) window.addEventListener(type, resume, true);
      else window.removeEventListener(type, resume, true);
    }
  };
  const set = (on: boolean) => {
    if (told === on) return;
    told = on;
    listen(on);
    tell({ type: "needs_click", on });
  };
  return {
    check() {
      if (!blocked()) {
        since = null;
        set(false);
      } else if (Date.now() - (since ??= Date.now()) >= NEEDS_CLICK_MS) set(true);
    },
    stop: () => set(false),
  };
}

/** A start or a takeover that waits for the server. Each takeover gives the session a new id, so two at
 * once would leave this window with one that is no longer valid. */
let joining: Promise<void> | null = null;

function join(run: () => Promise<void>): Promise<void> {
  const mine = run().finally(() => {
    if (joining === mine) joining = null;
  });
  joining = mine;
  return mine;
}

export async function startAssistant(args: Record<string, unknown>): Promise<void> {
  if (!voiceAllowedHere()) throw VOICE_NEEDS_HTTPS;
  while (joining) await joining.catch(() => {});
  return join(async () => {
    try {
      const { session } = await serverWithin<{ session: string }>(JOIN_TIMEOUT_MS, "va_start", args);
      joined++;
      void runRelay(session);
    } catch (e) {
      wake.release();
      throw e;
    }
  });
}

/** Carries on here with the session the server has: after a reload, or from another window. */
export async function attachAssistant(): Promise<void> {
  if (relaySession || joining) return;
  if (!voiceAllowedHere()) {
    toast.error("Couldn't move the conversation here", { description: VOICE_NEEDS_HTTPS });
    return;
  }
  return join(async () => {
    try {
      const { session, paused } = await serverWithin<{ session: string | null; paused?: boolean }>(
        JOIN_TIMEOUT_MS,
        "va_attach",
      );
      if (!session) return tell({ type: "none" });
      joined++;
      void runRelay(session);
      tell({ type: "attached", paused: !!paused });
    } catch (e) {
      toast.error("Couldn't move the conversation here", { description: typeof e === "string" ? e : undefined });
    }
  });
}

// ---- the wake phrase -----------------------------------------------------------------

const WAKE_SEND_EVERY_MS = 250;
const WAKE_REFRESH_MS = 15_000;
const WAKE_MIC_RETRY_MS = 10_000;
/** Audio kept while the server is busy hearing earlier audio; older audio is dropped (as the
 * desktop app's listener does). */
const WAKE_MAX_BACKLOG = SPEECH_RATE * 20;
/** The microphone stays open this long for the session the wake phrase starts. */
const HOLD_MS = 12_000;
/** What is said meanwhile, at most this much of it. */
const HOLD_SECS = 8;

type Block = [samples: Float32Array, rate: number];

/** Keeps the last `secs` of blocks. */
function keepLastBlocks(blocks: Block[], secs: number) {
  let total = blocks.reduce((n, [s, rate]) => n + s.length / rate, 0);
  while (blocks.length && total > secs) {
    const [s, rate] = blocks.shift()!;
    total -= s.length / rate;
  }
}

/** The wake phrase's microphone between hearing it and the session taking over: open all the time, so
 * nothing said in between is lost. What it hears stays in this browser until the session asks for it. */
class HeldMic {
  sink: ((samples: Float32Array, rate: number) => void) | null = null;
  ended: (() => void) | null = null;
  private expiry: ReturnType<typeof setTimeout>;

  constructor(
    readonly mic: Mic,
    /** The name in settings it was opened with. */
    readonly device: string | null,
    /** What it heard after the wake phrase and the request that came with it. */
    private blocks: Block[],
    onExpired: () => void,
  ) {
    this.expiry = setTimeout(onExpired, HOLD_MS);
  }

  hear(samples: Float32Array, rate: number) {
    if (this.sink) return this.sink(samples, rate);
    this.blocks.push([samples, rate]);
    keepLastBlocks(this.blocks, HOLD_SECS);
  }

  /** Belongs to a session now: it is no longer let go by itself. */
  keep() {
    clearTimeout(this.expiry);
  }

  /** From now on it is the session's microphone: first what was kept, then what comes. */
  connect(sink: (samples: Float32Array, rate: number) => void, ended: () => void) {
    this.keep();
    this.ended = ended;
    this.sink = sink;
    for (const [samples, rate] of this.blocks) sink(samples, rate);
    this.blocks = [];
  }

  close() {
    this.keep();
    this.sink = () => {};
    this.mic.close();
  }
}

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
  held: null as HeldMic | null,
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
    } else if (!this.open && !this.held && this.mic.kind !== "opening" && Date.now() >= this.retryAt) {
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

  /** The microphone the wake phrase was heard with, for the session that starts. */
  takeHeld(): HeldMic | null {
    const held = this.held;
    this.held = null;
    held?.keep();
    return held;
  },

  /** No session came of it: back to listening for the phrase. */
  release() {
    const held = this.takeHeld();
    if (!held) return;
    held.close();
    this.refresh();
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
    // Everything since the last request, as it came: what follows the phrase is the session's.
    let since: Block[] = [];
    let held: HeldMic | null = null;
    let send = () => {};
    let sentAt = Date.now();
    const device = deviceName();
    try {
      const m = await openMic({
        deviceName: device,
        onAudio: (samples, rate) => {
          if (held) return held.hear(samples, rate);
          since.push([samples, rate]);
          keepLastBlocks(since, HOLD_SECS);
          if (!resampler || resampler.from !== rate) resampler = new Resampler(rate, SPEECH_RATE);
          audio.push(resampler.process(samples));
          audio.keepLast(WAKE_MAX_BACKLOG);
          // A page in the background gets its timers late, the microphone's audio not.
          if (Date.now() - sentAt >= WAKE_SEND_EVERY_MS) send();
        },
        onEnded: () => {
          if (held) {
            if (held.ended) held.ended();
            else if (this.held === held) this.release();
          } else if (this.open) this.fail("The microphone stopped working.");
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
      send = () => {
        if (this.open !== m) return;
        if (this.mic.kind === "needsClick" && m.running()) {
          this.mic = { kind: "listening" };
          this.publish();
        }
        if (sending || !audio.size) return;
        const pcm = toPcm16Base64(audio.take());
        since = [];
        sending = true;
        sentAt = Date.now();
        serverInvoke<{ heard: boolean; woke?: boolean; request?: string | null }>("va_wake_audio", {
          listener: listenerId,
          pcm,
        })
          .then(
            (r) => {
              if (!r.heard) return;
              // The session that comes now gets this microphone, and what it heard after the phrase
              // (a request in the same breath went to the server with it).
              if (this.open === m && (!r.woke || relaySession)) {
                this.open = null;
                this.closeMic({ kind: "off" });
                held = new HeldMic(m, device, since, () => this.held === held && this.release());
                this.held = held;
              }
              // A paused session was woken by the server; else the window starts one.
              const request = r.request ?? null;
              if (!r.woke) emitVoiceBus("va-wake", { request });
              else if (relaySession) {
                relayNow();
                tell({ type: "woken", request });
              }
            },
            (e) => {
              // Too many browsers listening, or the model won't load.
              if (this.open === m) this.fail(typeof e === "string" ? e : String(e));
            },
          )
          .finally(() => {
            sending = false;
            if (Date.now() - sentAt >= WAKE_SEND_EVERY_MS) send();
          });
      };
      this.timer = setInterval(send, WAKE_SEND_EVERY_MS);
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
browserCommand("va_stop", () => stopAssistant());
browserCommand("va_set_muted", (args) => muteAssistant(!!args.muted));
// The phrase was heard, but this window starts nothing: listen for the next one.
onVoiceBus("va-wake-unused", () => wake.release());
browserCommand("va_wake_status", () => wakeStatus());

/** When this page was left with a session in it: a reload carries on with it. */
const SESSION_KEY = "kvistcode.vaSession";
/** A page that comes back later than this wasn't reloaded (a closed tab opened again, say): by then another
 * window may have the session. */
const RELOAD_MS = 30_000;

/** Whether `left` (what [`SESSION_KEY`] holds) says that this page was reloaded a moment ago. */
export function reloadedWithSession(left: string | null, now = Date.now()): boolean {
  const age = now - Number(left ?? NaN);
  return age >= 0 && age <= RELOAD_MS;
}

function followPage() {
  let carryOn = false;
  try {
    carryOn = reloadedWithSession(sessionStorage.getItem(SESSION_KEY));
    sessionStorage.removeItem(SESSION_KEY);
  } catch {
    // no storage: nothing to carry on with
  }
  let paired = serverConfig() !== null;
  let windowReady = false;
  const attach = () => {
    if (!carryOn || !paired || !windowReady) return;
    carryOn = false;
    void attachAssistant();
  };
  onServerReady(() => {
    paired = true;
    attach();
  });
  // The window listens for the assistant's events from here on.
  onVoiceBus("va-window-ready", () => {
    windowReady = true;
    attach();
  });
  onVoiceBus("va-attach", () => void attachAssistant());
  if (typeof window === "undefined") return;
  window.addEventListener("pagehide", () => {
    if (!relaySession) return;
    try {
      sessionStorage.setItem(SESSION_KEY, String(Date.now()));
    } catch {
      // the panel's "Talk here" still works
    }
  });
  window.addEventListener("pageshow", (e) => {
    // Back from the page cache with everything still in place.
    if (!(e as PageTransitionEvent).persisted) return;
    try {
      sessionStorage.removeItem(SESSION_KEY);
    } catch {
      // as above
    }
  });
}

if (host === "server") {
  // Listens for the wake phrase from the start, as the desktop app does (once paired).
  wake.start();
  // The server's window events, to where api.ts listens for them outside Tauri.
  onWindowEvent("va-event", (p) => {
    // Unmuted, or connected again: the microphone opens now, not at the next slow poll.
    if ((p as { type?: string } | null)?.type === "state") relayNow();
    emitVoiceBus("va-event", p);
  });
  onServerResync(() => tell({ type: "resync" }));
  followPage();
  onWindowEvent("voice-download", (p) => emitVoiceBus("voice-download", p));
  onWindowEvent("va-wake-status", (p) => wake.setServer(p as WakeStatus));
}
