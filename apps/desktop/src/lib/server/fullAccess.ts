// Settings a browser paired with phone access may keep but not turn on: agents that act without
// asking (a schedule's auto-approval, a trigger's "Run without asking"). The server refuses
// them too; this greys the control out first, with the reason. See docs/WEB-UI.md.

import { host, type Host } from "../host";
import { NEEDS_FULL, serverConfig, type ServerConfig } from "./transport";

/** Why `config`'s browser can't turn on agents that skip asking, on host `h`; undefined where it can. */
export function skipAskingReasonOn(h: Host, config: ServerConfig | null): string | undefined {
  if (h !== "server") return undefined;
  return config?.level === "full" ? undefined : NEEDS_FULL;
}

/**
 * Why this browser can't turn on agents that skip asking; undefined where it can (always in the
 * app). `alreadyOn`: the setting is on already, and keeping it is allowed.
 */
export function skipAskingReason(alreadyOn = false): string | undefined {
  return alreadyOn ? undefined : skipAskingReasonOn(host, serverConfig());
}
