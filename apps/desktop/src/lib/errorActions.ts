import { PAGE_LABEL, parseSection, type SettingsPage } from "@/lib/settingsPages";
import type { SettingsSection } from "@/store/ui";

/** What an error is about, when another account could fix it: sign-in trouble or a used-up quota. */
export type AccountError = "auth" | "quota";

// Mirrors `looks_like_auth_error` in kvistcode-core (jsonrpc.rs).
const AUTH_WORDS = new Set([
  "auth",
  "authentication",
  "unauthenticated",
  "unauthorized",
  "login",
  "401",
  "reauthenticate",
]);
const AUTH_PHRASES = [
  "log in",
  "sign in",
  "not logged in",
  "invalid api key",
  "invalid x api key",
  "api key not valid",
  "api key is missing",
];
const QUOTA_WORDS = new Set(["quota", "429"]);
const QUOTA_PHRASES = [
  "rate limit",
  "usage limit",
  "credit balance",
  "insufficient credits",
  "insufficient balance",
  "out of credits",
];

/** "auth" or "quota" when switching the agent to another account could fix the error, else null. */
export function accountError(text: string): AccountError | null {
  const words = text
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter(Boolean);
  const joined = ` ${words.join(" ")} `;
  const has = (set: Set<string>, phrases: string[]) =>
    words.some((w) => set.has(w)) || phrases.some((p) => joined.includes(` ${p} `));
  if (has(AUTH_WORDS, AUTH_PHRASES)) return "auth";
  if (has(QUOTA_WORDS, QUOTA_PHRASES)) return "quota";
  return null;
}

const PAGE_BY_LABEL = new Map(
  (Object.entries(PAGE_LABEL) as [SettingsPage, string][]).map(([page, label]) => [label.toLowerCase(), page]),
);

/**
 * The settings section an error points to ("Install it from Settings → Providers."), or null. Only a
 * named place counts: a generic error doesn't get an "Open settings" button.
 */
export function settingsTarget(text: string): SettingsSection | null {
  const m = /\bSettings\s*(?:→|->|>)\s*([A-Za-z][A-Za-z &-]*)/.exec(text);
  if (!m) return null;
  const name = m[1].trim().toLowerCase();
  // The longest page label the text starts with ("Models & spending", "Phone & remote").
  let best: SettingsPage | null = null;
  let bestLen = 0;
  for (const [label, page] of PAGE_BY_LABEL) {
    if ((name === label || name.startsWith(`${label} `)) && label.length > bestLen) {
      best = page;
      bestLen = label.length;
    }
  }
  if (best) return best;
  // Older names: "Agent tools", "Custom agents", "Storage".
  const words = name.split(/\s+/);
  return parseSection(words.slice(0, 2).join("-")) ?? parseSection(words[0]);
}
