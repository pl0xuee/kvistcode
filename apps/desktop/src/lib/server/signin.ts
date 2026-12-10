// Signing in from the browser when served by kvistcode-server. The server runs the provider's
// no-browser sign-in (`claude auth login`, `codex login --device-auth`…) and hands the page its
// link and code; a code the provider's page shows is pasted back here. Installs started from the
// page stream as terminal events with a `task-` id: input and Stop go to task_input/task_stop.
// All of these commands need a browser paired with full access.

import { api } from "@/lib/api";
import { host } from "@/lib/host";
import { serverInvoke } from "./transport";

/** Where API keys are kept: the keychain of the computer running Kvistcode. */
export const KEY_STORE = host === "server" ? "the Kvistcode server's secret store" : "your OS keychain";

export type SigninPhase = "installing" | "starting" | "waiting" | "verifying" | "done" | "failed" | "cancelled";

export interface SigninView {
  id: string;
  accountId: string;
  /** "Claude Code", "Codex", ... */
  tool: string;
  flow: "paste_code" | "device_code" | "gemini" | "other";
  phase: SigninPhase;
  /** The sign-in link to open. */
  url: string | null;
  /** The code to type into the provider's page (device sign-in). */
  deviceCode: string | null;
  /** The tool asks for the code the provider's page shows. */
  asksForCode: boolean;
  codeSent: boolean;
  /** What the tool printed (plain text; codes sent are hidden). */
  log: string;
  message: string | null;
  signedIn: boolean | null;
  command: string;
  /** Bumped on every change: pass it back as `after` to wait for the next one. */
  version: number;
}

/** A sign-in the server runs for this page (the id `login_account` answered on the server). */
export const isSigninId = (id: string) => id.startsWith("signin-");
/** An install the server runs for this page. */
export const isServerTask = (id: string) => id.startsWith("task-");

/** The sign-in now, or once it changes past `after` (the server waits up to ~20 s). */
export function signinStatus(signinId: string, after?: number): Promise<SigninView> {
  return serverInvoke<SigninView>("signin_status", { signinId, after: after ?? null });
}

export function signinCode(signinId: string, code: string): Promise<void> {
  return serverInvoke<void>("signin_code", { signinId, code });
}

export function signinCancel(signinId: string): Promise<void> {
  return serverInvoke<void>("signin_cancel", { signinId });
}

export const signinFinished = (phase: SigninPhase) => phase === "done" || phase === "failed" || phase === "cancelled";

/** What the page asks the person to do now. */
export type SigninStep =
  | { kind: "busy"; text: string }
  | { kind: "open"; url: string; deviceCode: string | null; pasteCode: boolean }
  | { kind: "finished"; ok: boolean; text: string };

export function signinStep(v: SigninView): SigninStep {
  switch (v.phase) {
    case "installing":
      return { kind: "busy", text: `Installing ${v.tool} on the server…` };
    case "starting":
      return { kind: "busy", text: `Starting ${v.tool}'s sign-in…` };
    case "verifying":
      return { kind: "busy", text: "Checking the sign-in…" };
    case "done":
      return { kind: "finished", ok: v.signedIn !== false, text: v.message ?? "Signed in." };
    case "failed":
      return { kind: "finished", ok: false, text: v.message ?? "The sign-in didn't finish." };
    case "cancelled":
      return { kind: "finished", ok: false, text: v.message ?? "Sign-in stopped." };
    case "waiting":
      if (!v.url) return { kind: "busy", text: `Waiting for ${v.tool}…` };
      return {
        kind: "open",
        url: v.url,
        deviceCode: v.flow === "device_code" ? v.deviceCode : null,
        // A device sign-in finishes on the provider's page; the others print a code to paste here.
        pasteCode: v.flow !== "device_code" && !v.codeSent,
      };
  }
}

/** Only web links open in a new tab (never `javascript:` or a file). */
export function safeLink(url: string): string | null {
  try {
    const u = new URL(url);
    return u.protocol === "https:" || u.protocol === "http:" ? u.toString() : null;
  } catch {
    return null;
  }
}

/** Typing into, resizing and stopping what a terminal dialog shows, wherever it runs. */
export function terminalControls(terminalId: string) {
  if (host === "server" && isServerTask(terminalId)) {
    return {
      write: (data: string) => serverInvoke<void>("task_input", { terminalId, data }),
      resize: (_cols: number, _rows: number) => Promise.resolve(),
      kill: () => serverInvoke<void>("task_stop", { terminalId }),
    };
  }
  if (host === "server" && isSigninId(terminalId)) {
    return {
      write: (_data: string) => Promise.resolve(),
      resize: (_cols: number, _rows: number) => Promise.resolve(),
      kill: () => signinCancel(terminalId),
    };
  }
  return {
    write: (data: string) => api.terminalWrite(terminalId, data),
    resize: (cols: number, rows: number) => api.terminalResize(terminalId, cols, rows),
    kill: () => api.terminalKill(terminalId),
  };
}
