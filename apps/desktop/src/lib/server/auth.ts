// Pairing and token storage for the desktop UI served by kvistcode-server. The same rules and the
// same storage keys as the phone app (apps/remote/src/lib/auth.ts), so a browser paired for one is
// paired for the other. The `armada.*` names are legacy and must stay (installed copies use them).

export const TOKEN_KEY = "armada.token";
export const TOKEN_SCOPE_KEY = "armada.tokenScope";
export const SHARED_TOKEN_KEY = "armada.sharedToken";

export type Scope = "owner" | "viewer";
export type DeviceLevel = "phone" | "full";

export interface Session {
  scope: Scope;
  agentId: string | null;
  version: string;
  headless: boolean;
  /** Owners only: what the device was paired for ("phone" if the server doesn't say). */
  level: DeviceLevel;
  /** SHA-256 fingerprint of the server's own HTTPS certificate (`kvistcode-server --lan --https`), else null. */
  tlsFingerprint: string | null;
  /** The server's home folder (paths show it as `~`); null for share links. */
  home: string | null;
  /** The server's time zone, e.g. "Europe/Oslo, UTC+01:00"; null for share links or older servers. */
  timeZone: string | null;
}

/** An HTTP failure: `status` 0 = no response at all. */
export class ServerError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "ServerError";
    this.status = status;
  }
}

const ls = {
  get(key: string): string | null {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  },
  set(key: string, value: string) {
    try {
      localStorage.setItem(key, value);
    } catch {
      // Not persisted: this tab still works.
    }
  },
  remove(key: string) {
    try {
      localStorage.removeItem(key);
    } catch {
      // ignore
    }
  },
};

/** Tokens are URL-safe/base64 strings; anything else pasted is not a token. */
export function isPlausibleToken(t: string): boolean {
  return /^[A-Za-z0-9._~+/=-]{8,1024}$/.test(t);
}

/** One-time pairing codes are 32 hex characters (device and share tokens are 64). */
export function isPairingCode(t: string): boolean {
  return /^[0-9a-f]{32}$/i.test(t);
}

function fragmentParam(hash: string, name: "pair" | "token"): string | null {
  const m = new RegExp(`(?:^#|[#&?/])${name}=([^&]*)`).exec(hash);
  if (!m) return null;
  let raw = m[1];
  try {
    raw = decodeURIComponent(raw);
  } catch {
    // keep raw
  }
  return raw;
}

export function pairCodeFromHash(hash: string): string | null {
  const raw = fragmentParam(hash, "pair");
  return raw !== null && isPairingCode(raw) ? raw : null;
}

export function tokenFromHash(hash: string): string | null {
  const raw = fragmentParam(hash, "token");
  return raw !== null && isPlausibleToken(raw) ? raw : null;
}

export interface LinkToken {
  pairCode: string | null;
  /** A token from the link, not validated yet. */
  candidate: string | null;
}

/** Takes a pairing code or token out of the address bar, scrubbing it from the URL and history. */
export function takeLinkToken(): LinkToken {
  const hash = location.hash;
  if (!/(?:^#|[#&?/])(?:token|pair)=/.test(hash)) return { pairCode: null, candidate: null };
  const pairCode = pairCodeFromHash(hash);
  const candidate = pairCode ? null : tokenFromHash(hash);
  history.replaceState(null, "", `${location.pathname}${location.search}`);
  return { pairCode, candidate };
}

export type Pasted = { kind: "pair"; code: string } | { kind: "token"; token: string } | { kind: "invalid" };

/** Whatever was pasted on the pairing screen: a pairing link from this server, a code, or a token. */
export function parsePasted(input: string): Pasted {
  const text = input.trim();
  if (!text) return { kind: "invalid" };
  if (/^https?:\/\//i.test(text)) {
    let url: URL;
    try {
      url = new URL(text);
    } catch {
      return { kind: "invalid" };
    }
    // A link to another server would pair that one, not this page: refuse it here.
    if (url.origin !== location.origin) return { kind: "invalid" };
    const code = pairCodeFromHash(url.hash);
    if (code) return { kind: "pair", code };
    const token = tokenFromHash(url.hash);
    return token ? { kind: "token", token } : { kind: "invalid" };
  }
  const fragment = text.startsWith("#") ? text : `#${text}`;
  const code = pairCodeFromHash(fragment) ?? (isPairingCode(text) ? text : null);
  if (code) return { kind: "pair", code };
  const token = tokenFromHash(fragment) ?? (isPlausibleToken(text) ? text : null);
  return token ? { kind: "token", token } : { kind: "invalid" };
}

/** The validated pairing of this browser (shared with the phone app). */
export function pairedToken(): { token: string; scope: Scope | null } | null {
  const token = ls.get(TOKEN_KEY);
  if (!token) return null;
  const scope = ls.get(TOKEN_SCOPE_KEY);
  return { token, scope: scope === "owner" || scope === "viewer" ? scope : null };
}

/**
 * Keeps a token `/api/session` just accepted, as the phone app does: a read-only link opened on a
 * browser already paired as owner stays for this tab only, and the pairing stays.
 */
export function adoptValidatedToken(token: string, scope: Scope): "stored" | "shared" {
  const paired = pairedToken();
  if (scope === "viewer" && paired && paired.token !== token && paired.scope !== "viewer") {
    try {
      sessionStorage.setItem(SHARED_TOKEN_KEY, token);
    } catch {
      // ignore
    }
    return "shared";
  }
  ls.set(TOKEN_KEY, token);
  ls.set(TOKEN_SCOPE_KEY, scope);
  try {
    sessionStorage.removeItem(SHARED_TOKEN_KEY);
  } catch {
    // ignore
  }
  return "stored";
}

/** Forgets the pairing, only if it is still `token` (a newer pairing survives). */
export function clearPairing(token: string): boolean {
  if (ls.get(TOKEN_KEY) !== token) return false;
  ls.remove(TOKEN_KEY);
  ls.remove(TOKEN_SCOPE_KEY);
  return true;
}

async function readError(res: Response): Promise<string | null> {
  const text = await res.text().catch(() => "");
  try {
    const v = JSON.parse(text) as { error?: unknown };
    return typeof v.error === "string" ? v.error : null;
  } catch {
    return null;
  }
}

/** A plain message for a failed request. */
export function describeStatus(status: number, server: string | null): string {
  if (server) return server;
  if (status === 0) return "Can't reach the Kvistcode server. Check that it is running and reachable.";
  if (status === 401) return "This browser isn't paired with the Kvistcode server.";
  if (status === 421) return "Open the address the Kvistcode server printed (or its pairing link).";
  if (status === 429) return "Too many attempts. Try again in a few minutes.";
  return `Request failed (${status}).`;
}

export async function getJson(path: string, token: string): Promise<unknown> {
  let res: Response;
  try {
    res = await fetch(path, {
      headers: { Authorization: `Bearer ${token}`, Accept: "application/json" },
      cache: "no-store",
      credentials: "omit",
    });
  } catch {
    throw new ServerError(0, describeStatus(0, null));
  }
  if (!res.ok) throw new ServerError(res.status, describeStatus(res.status, await readError(res)));
  return res.json();
}

export async function fetchSession(token: string): Promise<Session> {
  const v = (await getJson("/api/session", token)) as Partial<Session> & { scope?: unknown };
  if (v.scope !== "owner" && v.scope !== "viewer")
    throw new ServerError(502, "The server sent an answer this page couldn't read.");
  return {
    scope: v.scope,
    agentId: v.agentId ?? null,
    version: v.version ?? "",
    headless: !!v.headless,
    level: v.level === "full" ? "full" : "phone",
    tlsFingerprint: typeof v.tlsFingerprint === "string" ? v.tlsFingerprint : null,
    home: typeof v.home === "string" ? v.home : null,
    timeZone: typeof v.timeZone === "string" ? v.timeZone : null,
  };
}

/** Trades a one-time pairing code for this browser's own token (unauthenticated: the code is the credential). */
export async function pairDevice(code: string, deviceName: string): Promise<{ token: string; scope: Scope }> {
  let res: Response;
  try {
    res = await fetch("/api/pair", {
      method: "POST",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify({ code, deviceName }),
      cache: "no-store",
      credentials: "omit",
    });
  } catch {
    throw new ServerError(0, describeStatus(0, null));
  }
  if (!res.ok) throw new ServerError(res.status, describeStatus(res.status, await readError(res)));
  const out = (await res.json().catch(() => null)) as { token?: unknown; scope?: unknown } | null;
  if (!out || typeof out.token !== "string" || (out.scope !== "owner" && out.scope !== "viewer"))
    throw new ServerError(502, "The server sent an answer this page couldn't read.");
  return { token: out.token, scope: out.scope };
}

/** A name the server lists this browser under (Settings shows it), from the user agent. */
export function deviceName(): string {
  const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
  const browser = /Firefox\//.test(ua)
    ? "Firefox"
    : /Edg\//.test(ua)
      ? "Edge"
      : /Chrome\//.test(ua)
        ? "Chrome"
        : /Safari\//.test(ua)
          ? "Safari"
          : "Browser";
  const os = /Mac OS X/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : "";
  return `${browser}${os ? ` on ${os}` : ""} (desktop view)`;
}
