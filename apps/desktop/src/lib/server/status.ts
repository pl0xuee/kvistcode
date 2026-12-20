// The headless server at a glance, through the web-only command `server_status` (the same
// facts `kvistcode-server --status` prints). Only kvistcode-server answers it.

import { serverInvoke } from "./transport";

/** What `server_status` answers (kvistcode-remote's `ServerStatus`). */
export interface ServerStatus {
  version: string;
  /** How browsers reach it, in words ("Tailscale", "LAN", "This computer only"). */
  mode: string;
  address: string | null;
  /** Unix ms. */
  startedAt: number | null;
  uptimeSecs: number | null;
  /** Why the server started this time ("Update from 1.1.4"). */
  lastRestart: string | null;
  /** null: updates are off (--no-tool-updates). */
  autoUpdate: boolean | null;
  /** The last update check (unix ms). */
  lastCheck: number | null;
  /** A newer version that is out but not installed. */
  updateAvailable: string | null;
  /** A version installed and waiting for a restart. */
  updateWaiting: string | null;
  /** Tailscale's state in words, while the server is reached over Tailscale. */
  tailscale: string | null;
  fullDevices: number;
  phoneDevices: number;
  agentsWorking: number;
  agentsWaiting: number;
}

/** The server's status. Rejects with a message (and always in the desktop app). */
export function serverStatus(): Promise<ServerStatus> {
  return serverInvoke<ServerStatus>("server_status");
}
