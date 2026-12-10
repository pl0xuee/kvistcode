// GitHub sign-in for the desktop UI served by kvistcode-server. The desktop app runs
// `gh auth login` in a terminal window; a browser has no terminal on the server, so the server
// runs gh's device sign-in instead (`github_login`): it answers with a one-time code and the
// github.com page to enter it on, then `github_login_wait` answers once gh has finished (or
// after ~25 s, so this asks again) and `github_login_cancel` stops it.
// See crates/kvistcode-remote/src/commands/github.rs.

import { serverInvoke } from "./transport";

export type DeviceLoginState = "idle" | "starting" | "waiting" | "done" | "failed" | "cancelled";

export interface DeviceLogin {
  state: DeviceLoginState;
  code: string | null;
  url: string | null;
  error: string | null;
}

/** Where GitHub's one-time codes are entered. */
export const DEVICE_URL = "https://github.com/login/device";

/** The page to open for the code: the server's, if it is on github.com, else GitHub's usual one. */
export function deviceUrl(url: string | null | undefined): string {
  if (!url) return DEVICE_URL;
  try {
    const u = new URL(url);
    if (u.protocol === "https:" && u.hostname === "github.com") return u.href;
  } catch {
    // not a URL
  }
  return DEVICE_URL;
}

export const isRunning = (s: DeviceLogin) => s.state === "starting" || s.state === "waiting";

type Call = (command: "github_login" | "github_login_wait") => Promise<DeviceLogin>;

const call: Call = (command) => serverInvoke<DeviceLogin>(command);

/**
 * Starts (or joins) the server's sign-in and follows it until it ends or `stopped()` says to
 * stop following; `onUpdate` gets every state seen. Resolves with the last one.
 */
export async function followDeviceLogin(
  onUpdate: (s: DeviceLogin) => void,
  stopped: () => boolean,
  invoke: Call = call,
): Promise<DeviceLogin> {
  let s = await invoke("github_login");
  onUpdate(s);
  while (isRunning(s) && !stopped()) {
    s = await invoke("github_login_wait");
    if (stopped()) break;
    onUpdate(s);
  }
  return s;
}

/** Stops the server's sign-in (fine when none runs). */
export function cancelDeviceLogin(): Promise<DeviceLogin> {
  return serverInvoke<DeviceLogin>("github_login_cancel");
}
