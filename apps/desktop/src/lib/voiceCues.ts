// Short quiet tones for the voice assistant, so you know without looking that it heard you, is
// listening, rests or failed. Generated, and unlike the alert sounds on purpose. Each is over within
// 150 ms: on speakers the microphone may hear it.

export type VoiceCue = "heard" | "ready" | "rest" | "failed";

/** [frequency in Hz, start, length], in seconds. */
export const CUES: Record<VoiceCue, [hz: number, at: number, secs: number][]> = {
  heard: [[784, 0, 0.09]],
  ready: [
    [587, 0, 0.07],
    [880, 0.06, 0.08],
  ],
  rest: [
    [659, 0, 0.07],
    [440, 0.06, 0.08],
  ],
  failed: [
    [294, 0, 0.06],
    [220, 0.07, 0.08],
  ],
};

const LOUDNESS = 0.12;
/** Too late to mean anything (the browser held the sound back). */
const LATE_MS = 400;

let ctx: AudioContext | null = null;
let idle: ReturnType<typeof setTimeout> | undefined;

/** `volume`: 0..1, the one from Alerts & sounds. */
export function voiceCue(kind: VoiceCue, volume: number): void {
  if (!(volume > 0) || typeof AudioContext === "undefined") return;
  try {
    const c = (ctx ??= new AudioContext());
    clearTimeout(idle);
    // A context left running costs power.
    idle = setTimeout(() => void c.suspend().catch(() => {}), 1000);
    if (c.state === "running") return ring(c, kind, volume);
    const asked = Date.now();
    void c
      .resume()
      .then(() => Date.now() - asked < LATE_MS && ring(c, kind, volume))
      .catch(() => {});
  } catch {
    // no sound here
  }
}

function ring(c: AudioContext, kind: VoiceCue, volume: number) {
  for (const [hz, at, secs] of CUES[kind]) {
    const osc = c.createOscillator();
    const gain = c.createGain();
    const from = c.currentTime + 0.01 + at;
    osc.frequency.value = hz;
    // Faded in and out: a tone that starts or stops at once clicks.
    gain.gain.setValueAtTime(0, from);
    gain.gain.linearRampToValueAtTime(LOUDNESS * Math.min(1, volume), from + 0.01);
    gain.gain.linearRampToValueAtTime(0, from + secs);
    osc.connect(gain).connect(c.destination);
    osc.start(from);
    osc.stop(from + secs);
  }
}
