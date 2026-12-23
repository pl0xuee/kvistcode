import { clsx, type ClassValue } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

/**
 * The type steps in styles/tokens.css (@theme), so cn() lets a later size replace an earlier one. They are
 * the only font sizes to use: scripts/check_tokens.py flags Tailwind's own (text-xs, text-sm, …) and
 * arbitrary px sizes. `meta` and `small` are older names for caption and body.
 */
export const FONT_SIZE_TOKENS = ["micro", "caption", "body", "copy", "title", "heading", "display", "meta", "small"];

const twMerge = extendTailwindMerge({ extend: { theme: { text: FONT_SIZE_TOKENS } } });

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export const isMac =
  typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent);

/** Platform-aware modifier label for shortcut hints. */
export const modKey = isMac ? "⌘" : "Ctrl";

export function uuid(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) return crypto.randomUUID();
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    const r = (Math.random() * 16) | 0;
    return (c === "x" ? r : (r & 0x3) | 0x8).toString(16);
  });
}

export function errorMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message || e.name || "Something went wrong";
  if (e === null || e === undefined) return "Something went wrong";
  // A plain object (a plugin's error, a rejected response): show its message, never the raw JSON.
  if (typeof e === "object") {
    const o = e as { message?: unknown; error?: unknown };
    if (typeof o.message === "string" && o.message) return o.message;
    if (typeof o.error === "string" && o.error) return o.error;
  }
  try {
    return JSON.stringify(e) ?? String(e);
  } catch {
    return String(e);
  }
}

/** Last path segment, works for both / and \ separators. */
export function basename(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

// In a browser (the UI served by kvistcode-server) paths are the server's: `~` is its home
// folder, which it sends, never this computer's. `undefined`: the desktop app.
let serverHome: string | null | undefined;

/** The server's home folder, from its session (null: don't shorten paths). */
export function setServerHome(home: string | null): void {
  const h = home?.replace(/[\\/]+$/, "") ?? "";
  serverHome = h || null;
}

// The headless server's time zone (its quiet hours follow the server's clock); null: unknown.
let serverTimeZone: string | null = null;
let serverTimeZoneAt: number | undefined;

/** The server's time zone, from its session. */
export function setServerTimeZone(tz: string | null, at: number = Date.now()): void {
  serverTimeZone = tz || null;
  serverTimeZoneAt = serverTimeZone ? at : undefined;
}

export function getServerTimeZone(): string | null {
  return serverTimeZone;
}

/** When `getServerTimeZone()` was read (used to verify the zone name against its reported offset). */
export function getServerTimeZoneAt(): number | undefined {
  return serverTimeZoneAt;
}

/** Shorten a home-relative path for display. */
export function prettyPath(path: string): string {
  if (serverHome !== undefined) {
    const h = serverHome;
    if (!h || !path.startsWith(h)) return path;
    const rest = path.slice(h.length);
    return rest === "" || /^[\\/]/.test(rest) ? `~${rest}` : path;
  }
  return path.replace(/^\/(home|Users)\/[^/]+/, "~").replace(/^[A-Z]:\\Users\\[^\\]+/i, "~");
}

/** Focusing a text box raises the on-screen keyboard here (a phone or tablet), so only do it when the user asked to type. */
export function keyboardOnScreen(): boolean {
  return typeof window !== "undefined" && !!window.matchMedia?.("(pointer: coarse)").matches;
}

/** Smooth scrolling from script, unless the user asked for reduced motion (CSS can't reach scrollTo). */
export function scrollBehavior(): ScrollBehavior {
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
    ? "auto"
    : "smooth";
}

export function clamp(n: number, min: number, max: number) {
  return Math.min(max, Math.max(min, n));
}

export function isEditableTarget(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  return t.isContentEditable || t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT";
}
