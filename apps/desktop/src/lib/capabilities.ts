// What this host can do. The desktop app (and the browser mock) can do everything; the UI served
// by kvistcode-server runs in someone's browser, far from the server's microphone, windows and
// editors, and only has the commands the server serves over HTTP. Controls for something
// unavailable stay visible but greyed out, with `reason` as their tooltip.

import { host, type Host } from "./host";
import { canInvoke } from "./server/transport";

export type Capability =
  /** Dictation and the voice assistant (microphone and speakers of the computer running Kvistcode). */
  | "voice"
  /** The desktop app's own updater. */
  | "updater"
  /** Opening files in a code editor on the computer running Kvistcode. */
  | "openInEditor"
  /** Minimize/maximize/close buttons and window dragging. */
  | "windowControls";

export type CapabilityState = { available: true } | { available: false; reason: string };

const AVAILABLE: CapabilityState = { available: true };

const DESKTOP_ONLY: Record<Capability, string> = {
  voice: "Voice works in the desktop app only.",
  updater: "The server updates itself (kvistcode-server --update).",
  openInEditor: "Opening files in an editor works in the desktop app only.",
  windowControls: "Not needed in a browser.",
};

export function capabilityOn(h: Host, name: Capability): CapabilityState {
  return h === "server" ? { available: false, reason: DESKTOP_ONLY[name] } : AVAILABLE;
}

export function capability(name: Capability): CapabilityState {
  return capabilityOn(host, name);
}

/** The tooltip for a greyed-out control, or undefined when it works here. */
export function unavailableReason(name: Capability): string | undefined {
  const c = capability(name);
  return c.available ? undefined : c.reason;
}

/** Whether `command` can be called here: always in the app and the mock; on the server, if it is served (at this browser's level). */
export function commandAvailable(command: string): boolean {
  return host !== "server" || canInvoke(command);
}
