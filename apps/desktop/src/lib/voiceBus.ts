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

export function setVaRelaying(on: boolean): void {
  relaying = on;
}

/** Whether the assistant's session belongs to this window: always in the desktop app, which has only one. */
export function vaSessionHere(): boolean {
  return !isServerHost() || relaying;
}
