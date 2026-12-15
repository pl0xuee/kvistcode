// Before the desktop UI served by kvistcode-server starts: pair this browser (or reuse its
// pairing), check the token, and learn which commands the server serves. Only owners get in;
// read-only share links belong to the phone view.

import {
  adoptValidatedToken,
  clearPairing,
  deviceName,
  fetchSession,
  getJson,
  pairDevice,
  pairedToken,
  parsePasted,
  ServerError,
  takeLinkToken,
  type DeviceLevel,
  type Session,
} from "./auth";
import { configureServer, UNPAIRED_KEY } from "./transport";
import { setServerCertificate } from "./certificate";
import { setServerHome, setServerTimeZone } from "../utils";

// Commands the browser answers itself (./browser/*.ts), registered before the app starts (they
// listen for `onServerReady`, so before `configureServer`). Loaded apart: the desktop app's
// bundle never runs them.
let browserCommands: Promise<unknown> | null = null;
function loadBrowserCommands(): Promise<unknown> {
  browserCommands ??= import("./browser");
  return browserCommands;
}

export type GateState =
  | { kind: "checking" }
  | { kind: "ready"; session: Session }
  /** Not paired (or the pairing stopped working): show the pairing screen. */
  | { kind: "pair"; error: string | null }
  /** A read-only link: the desktop view needs an owner. */
  | { kind: "viewer" }
  /** The server didn't answer, or answered with an error. */
  | { kind: "offline"; message: string };

const EXPIRED = "That link has expired or was revoked. Ask for a new one.";
const UNPAIRED = "This browser's pairing was removed or has expired. Pair it again.";
const NOT_A_LINK = "That isn't a pairing link or code from this server.";

function failure(e: unknown, onUnauthorized: GateState): GateState {
  if (e instanceof ServerError && [401, 403, 404, 410].includes(e.status)) return onUnauthorized;
  return { kind: "offline", message: e instanceof Error ? e.message : String(e) };
}

/** Checks `token` and, for an owner, loads the command list. `fromLink`: not stored yet. */
export async function connect(token: string | null, fromLink = false): Promise<GateState> {
  if (!token) return { kind: "pair", error: null };
  try {
    await loadBrowserCommands();
  } catch {
    browserCommands = null;
    return { kind: "offline", message: "Couldn't load the app from the server." };
  }
  let session: Session;
  try {
    session = await fetchSession(token);
  } catch (e) {
    if (e instanceof ServerError && e.status === 401) {
      if (!fromLink) clearPairing(token);
      return { kind: "pair", error: fromLink ? EXPIRED : null };
    }
    return failure(e, { kind: "pair", error: null });
  }
  if (session.scope !== "owner") return { kind: "viewer" };
  if (fromLink) adoptValidatedToken(token, "owner");
  setServerCertificate(session.tlsFingerprint);
  setServerHome(session.home);
  setServerTimeZone(session.timeZone);
  let level: DeviceLevel = session.level;
  try {
    const list = (await getJson("/api/invoke", token)) as {
      level?: unknown;
      commands?: Record<string, unknown>;
    } | null;
    if (list?.level === "full" || list?.level === "phone") level = list.level;
    const commands: Record<string, DeviceLevel> = {};
    for (const [name, need] of Object.entries(list?.commands ?? {}))
      commands[name] = need === "full" ? "full" : "phone";
    configureServer({ token, level, commands });
  } catch (e) {
    return failure(e, { kind: "pair", error: null });
  }
  return { kind: "ready", session: { ...session, level } };
}

async function pairWith(code: string): Promise<GateState> {
  try {
    const out = await pairDevice(code, deviceName());
    if (out.scope !== "owner") return { kind: "viewer" };
    adoptValidatedToken(out.token, out.scope);
    return connect(out.token);
  } catch (e) {
    // A refused code (used, expired, too many tries) stays on the pairing screen with the reason.
    if (e instanceof ServerError && e.status !== 0 && e.status < 500)
      return { kind: "pair", error: [401, 403, 404, 410].includes(e.status) ? EXPIRED : e.message };
    return failure(e, { kind: "pair", error: EXPIRED });
  }
}

/** At startup: a pairing code or token in the address (scrubbed from it), else this browser's pairing. */
export async function openServerSession(): Promise<GateState> {
  const link = takeLinkToken();
  if (link.pairCode) return pairWith(link.pairCode);
  if (link.candidate) return connect(link.candidate, true);
  const state = await connect(pairedToken()?.token ?? null);
  // The server refused this browser while the app was open (see transport.ts `unpaired`).
  let unpaired = false;
  try {
    unpaired = sessionStorage.getItem(UNPAIRED_KEY) === "1";
    sessionStorage.removeItem(UNPAIRED_KEY);
  } catch {
    // no session storage
  }
  return unpaired && state.kind === "pair" && !state.error ? { kind: "pair", error: UNPAIRED } : state;
}

/** What was pasted on the pairing screen: a pairing link from this server, a code, or a token. */
export async function submitPasted(input: string): Promise<GateState> {
  const p = parsePasted(input);
  if (p.kind === "pair") return pairWith(p.code);
  if (p.kind === "token") return connect(p.token, true);
  return { kind: "pair", error: NOT_A_LINK };
}
