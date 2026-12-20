// What this host can do. The desktop app (and the browser mock) can do everything. The UI served
// by kvistcode-server has the commands the server lists at GET /api/invoke (at this browser's
// level) plus the ones the browser answers itself (./server/browser/), so a feature lights up by
// itself once its commands are served. Controls for something unavailable stay visible but greyed
// out, with `reason` as their tooltip: the desktop-only reason from scripts/web_commands/
// (./server/webCommands.gen.ts), "needs full access", or "not yet". See docs/WEB-UI.md.

import { host, type Host } from "./host";
import { DESKTOP_ONLY_REASONS } from "./server/webCommands.gen";
import { NEEDS_FULL, serverConfig, whyNot } from "./server/transport";
import { VOICE_NEEDS_HTTPS, voiceAllowedHere } from "./server/voiceAudio";

export type Capability =
  /** Dictation and the voice assistant. */
  | "voice"
  /** The desktop app's own updater. */
  | "updater"
  /** Opening files in a code editor on the computer running Kvistcode. */
  | "openInEditor"
  /** Minimize/maximize/close buttons and window dragging. */
  | "windowControls"
  /** The desktop app's tray, launch at login and global shortcuts (settings kvistcode-server keeps as they are). */
  | "desktopShell"
  /** Turning the phone server on, its port and network: kvistcode-server's start flags decide them. */
  | "remoteAccessSettings";

export type CapabilityState = { available: true } | { available: false; reason: string };

const AVAILABLE: CapabilityState = { available: true };

/**
 * What each capability needs. `commands`: available on the server once every one of them can be
 * called (one line per capability; most features need no entry here and use `commandState`).
 * `never`: something a page in a browser can't have at all.
 */
const NEEDS: Record<Capability, { commands: readonly string[] } | { never: string }> = {
  voice: { commands: ["voice_status", "voice_start", "voice_stop", "voice_cancel"] },
  updater: { commands: ["check_for_update", "install_update"] },
  openInEditor: { commands: ["detect_editors", "open_in_editor"] },
  windowControls: { never: "Not needed in a browser." },
  desktopShell: { never: "Belongs to the desktop app. The server has no window, tray or global shortcuts." },
  remoteAccessSettings: {
    never:
      "Set when kvistcode-server starts: --lan, --tailscale and --port. Restart it with other flags to change this.",
  },
};

/** Whether `command` can be called on host `h`, and why not. */
export function commandStateOn(h: Host, command: string): CapabilityState {
  if (h !== "server") return AVAILABLE;
  const why = whyNot(command);
  if (why === null) return AVAILABLE;
  // NEEDS_FULL ends in a command to copy, so it gets no full stop.
  const reason = DESKTOP_ONLY_REASONS[command] ?? (why.endsWith(".") || why === NEEDS_FULL ? why : `${why}.`);
  return { available: false, reason };
}

/** Whether `command` can be called here, and why not (for greying out the one control that calls it). */
export function commandState(command: string): CapabilityState {
  return commandStateOn(host, command);
}

export function capabilityOn(h: Host, name: Capability): CapabilityState {
  if (h !== "server") return AVAILABLE;
  const need = NEEDS[name];
  if ("never" in need) return { available: false, reason: need.never };
  for (const command of need.commands) {
    const c = commandStateOn(h, command);
    if (!c.available) return c;
  }
  // The browser's microphone needs a secure context (HTTPS, or localhost).
  if (name === "voice" && !voiceAllowedHere()) return { available: false, reason: VOICE_NEEDS_HTTPS };
  return AVAILABLE;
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
  return commandState(command).available;
}

/**
 * Whether this browser may change the settings only full access may change on the server: what
 * runs commands or weakens safety (custom agents, MCP servers, sandboxes, worktree setup, the local
 * MCP server, webhook URLs, the phone push URL). Always outside the server.
 */
export function fullAccessStateOn(h: Host): CapabilityState {
  if (h !== "server" || serverConfig()?.level === "full") return AVAILABLE;
  return { available: false, reason: NEEDS_FULL };
}

export function fullAccessState(): CapabilityState {
  return fullAccessStateOn(host);
}
