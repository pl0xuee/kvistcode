// In-page stand-in for the Tauri voice events, used by the browser mock backend.

import { isServerHost } from "./host";

type Listener = (payload: never) => void;
const listeners = new Map<string, Set<Listener>>();

export function onVoiceBus<T>(name: string, cb: (payload: T) => void): () => void {
  const set = listeners.get(name) ?? new Set<Listener>();
  listeners.set(name, set);
  set.add(cb as Listener);
  return () => set.delete(cb as Listener);
}

export function emitVoiceBus(name: string, payload?: unknown): void {
  for (const cb of listeners.get(name) ?? []) (cb as (p: unknown) => void)(payload);
}

// Every browser window hears about the assistant's session, but only one carries its audio (set by
// server/browser/voice.ts). It stays set while the session is paused or its connection drops.
let relaying = false;

/** What the window hears (as `va-relay`) about the part of a session that runs in the browser. */
export type VaRelayEvent =
  /** This window started or stopped carrying the audio. */
  | { type: "here"; here: boolean }
  /** Asked for with `va-attach`, or after a reload: it carries on here. */
  | { type: "attached"; paused: boolean }
  /** `va-attach` found no session. */
  | { type: "none" }
  /** Another window took over. */
  | { type: "moved" }
  /** The server has no such session any more (its own "ended" event may have been missed). */
  | { type: "closed" }
  /** Ended from here; the server's own "ended" event is still to come. */
  | { type: "stopped" }
  /** The server couldn't be reached for too long. */
  | { type: "lost" }
  /** The browser holds the sound or the microphone back until the page is clicked. */
  | { type: "needs_click"; on: boolean }
  /** The wake phrase woke this window's paused session. */
  | { type: "woken"; request: string | null }
  /** Events from the server may have been missed. */
  | { type: "resync" };

export function setVaRelaying(on: boolean): void {
  if (relaying === on) return;
  relaying = on;
  emitVoiceBus("va-relay", { type: "here", here: on } satisfies VaRelayEvent);
}

/** Whether the assistant's session belongs to this window: always in the desktop app, which has only one. */
export function vaSessionHere(): boolean {
  return !isServerHost() || relaying;
}
