// Settings → Phone & remote on the UI served by kvistcode-server: "Unpair all" signs out every
// paired phone and browser, this one too. The server hands the browser that asked a one-time code
// for its own level, and this pairs it again with it, so it isn't locked out. Revoking this
// browser's own device sends it to the pairing screen.

import { adoptValidatedToken, clearPairing, deviceName, pairDevice } from "./auth";
import { serverConfig, serverInvoke, whileRepairing } from "./transport";
import type { RemoteStatus } from "@/lib/types";

/** `remote_status` (and friends) as the server sends them to a browser. */
export type BrowserRemoteStatus = RemoteStatus & {
  /** The paired device this browser is. */
  currentDeviceId?: string | null;
  /** After "Unpair all": a one-time code that pairs this browser again. */
  repairCode?: string;
};

/** What "Unpair all" did to this browser. */
export type Repaired = "paired-again" | "signed-out";

/**
 * Unpairs every device and pairs this browser again. Resolves once the new pairing is stored (or
 * failed, and the old one is forgotten); the caller then reloads the page, which picks it up.
 */
export async function unpairAllAndPairAgain(
  rotate: () => Promise<BrowserRemoteStatus> = () => serverInvoke<BrowserRemoteStatus>("remote_rotate_token"),
): Promise<Repaired> {
  const old = serverConfig()?.token ?? null;
  return whileRepairing(async () => {
    const status = await rotate();
    try {
      if (!status.repairCode) throw new Error("no code");
      const out = await pairDevice(status.repairCode, deviceName());
      adoptValidatedToken(out.token, out.scope);
      return "paired-again";
    } catch {
      if (old) clearPairing(old);
      return "signed-out";
    }
  });
}

/** After revoking this browser's own device: forget the pairing (the page then shows the pairing screen). */
export function forgetThisBrowser(): void {
  const token = serverConfig()?.token;
  if (token) clearPairing(token);
}

/** Starts the app again with whatever pairing is stored now. */
export function reloadPage(): void {
  if (typeof location !== "undefined") location.reload();
}
