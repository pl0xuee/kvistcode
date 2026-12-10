// Modes that let an agent act without asking (Full access, Run without asking, Edit without
// asking, Sandbox only) can only be picked from a browser paired with full access; the server
// refuses them to phone-level pairings (`skips_asking` in kvistcode-core's config_memory.rs, the
// same rule). The menus show them greyed out there, with how to pair again.

import { host, type Host } from "../host";
import type { PermissionMode } from "../permissionModes";
import { serverConfig, type ServerConfig } from "./transport";

/** A permission control's values that still ask first (or only plan): fine at any level. */
const ASKING = new Set(["default", "ask", "untrusted", "plan"]);

/** The note under a menu with greyed-out modes. */
export const MODE_NEEDS_FULL =
  "Modes that run without asking need a browser paired with full access. Run `kvistcode-server --pair --full` on the server and open its link to pair this browser again.";

function phoneLevel(h: Host, config: ServerConfig | null): boolean {
  return h === "server" && config?.level !== "full";
}

/** Whether this browser may switch a permission control to `value` (pass only permission options). */
export function canPickMode(value: string, h: Host = host, config = serverConfig()): boolean {
  return !phoneLevel(h, config) || ASKING.has(value.trim().toLowerCase());
}

/**
 * Whether this browser may launch an agent in `mode`: never Full access from a phone-level pairing,
 * and Run without asking only when it is the default in Settings.
 */
export function canLaunchIn(
  mode: PermissionMode,
  defaultMode: string | undefined,
  h: Host = host,
  config = serverConfig(),
): boolean {
  if (!phoneLevel(h, config) || mode === "ask") return true;
  return mode !== "full" && mode === defaultMode;
}
