import type { AgentStatus, Provider } from "./types";

export interface ProviderMeta {
  id: Provider;
  name: string;
  short: string;
  vendor: string;
  /** CSS variable holding the identity color (theme aware). */
  colorVar: string;
  /** Raw hex, for places that need a literal value (SVG gradients). */
  hex: string;
  tagline: string;
}

/** The first-party runtimes, local models included (custom ACP agents are configured by the user). */
export type BuiltinProvider = Exclude<Provider, "custom">;

export const PROVIDERS: Record<Provider, ProviderMeta> = {
  claude: {
    id: "claude",
    name: "Claude",
    short: "Claude",
    vendor: "Anthropic",
    colorVar: "var(--claude)",
    hex: "#D97757",
    tagline: "Claude Code",
  },
  codex: {
    id: "codex",
    name: "ChatGPT (Codex)",
    short: "Codex",
    vendor: "OpenAI",
    colorVar: "var(--openai)",
    hex: "#10A37F",
    tagline: "Codex CLI",
  },
  grok: {
    id: "grok",
    name: "Grok",
    short: "Grok",
    vendor: "xAI",
    colorVar: "var(--grok)",
    hex: "#E5E7EB",
    tagline: "Grok Build",
  },
  gemini: {
    id: "gemini",
    name: "Gemini",
    short: "Gemini",
    vendor: "Google",
    colorVar: "var(--gemini)",
    hex: "#4285F4",
    tagline: "Antigravity CLI",
  },
  opencode: {
    id: "opencode",
    name: "OpenCode",
    short: "OpenCode",
    vendor: "OpenCode",
    colorVar: "var(--ok)",
    hex: "#3DDC97",
    tagline: "OpenCode CLI",
  },
  cursor: {
    id: "cursor",
    name: "Cursor",
    short: "Cursor",
    vendor: "Anysphere",
    colorVar: "var(--steel)",
    hex: "#9AA4B2",
    tagline: "Cursor CLI",
  },
  local: {
    id: "local",
    name: "Local model",
    short: "Local",
    vendor: "Your hardware",
    colorVar: "var(--accent)",
    hex: "#4FC3F7",
    tagline: "Ollama, LM Studio, llama.cpp",
  },
  custom: {
    id: "custom",
    name: "Custom agent",
    short: "Custom",
    vendor: "ACP",
    colorVar: "var(--violet)",
    hex: "#A78BFA",
    tagline: "Any ACP agent",
  },
};

export const PROVIDER_ORDER: BuiltinProvider[] = ["claude", "codex", "grok", "gemini", "opencode", "cursor", "local"];

export const CUSTOM_ACCOUNT_ID = "system-custom";

/** Sort key: built-ins in their usual order, custom agents last. */
export function providerRank(p: Provider): number {
  const i = (PROVIDER_ORDER as Provider[]).indexOf(p);
  return i < 0 ? PROVIDER_ORDER.length : i;
}

export interface StatusMeta {
  label: string;
  colorVar: string;
  /** Live states get pulse + glow. */
  live: boolean;
}

/** Presentation for an idle agent whose last turn just completed (the same words as Mission Control). */
export const DONE_META: StatusMeta = { label: "Ready to review", colorVar: "var(--ok)", live: false };

/** A turn that stopped on the account's usage limit: waiting for the reset, not a failure (amber, not red). */
export const LIMITED_META: StatusMeta = { label: "Rate limited", colorVar: "var(--warn)", live: false };

export const STATUS: Record<AgentStatus, StatusMeta> = {
  // --live is the accent unless a theme's accent shares a hue with warn, err or violet (styles/tokens.css).
  starting: { label: "Starting", colorVar: "var(--live)", live: true },
  working: { label: "Working", colorVar: "var(--live)", live: true },
  needs_permission: { label: "Needs you", colorVar: "var(--warn)", live: true },
  idle: { label: "Idle", colorVar: "var(--steel)", live: false },
  error: { label: "Error", colorVar: "var(--err)", live: false },
  interrupted: { label: "Interrupted", colorVar: "var(--violet)", live: false },
  stopped: { label: "Stopped", colorVar: "color-mix(in srgb, var(--steel) 55%, transparent)", live: false },
};

/**
 * Colours for accounts and custom agents: muted, and clear of the state hues (Working, Needs you, Error,
 * Ready, Interrupted), so an account dot next to a status never reads as one. Indigo first (the default).
 */
export const ACCOUNT_COLORS = [
  "#7B8FE0", // indigo
  "#4AB5AA", // teal
  "#DD88B5", // rose
  "#96BC5C", // lime
  "#C889D2", // orchid
  "#CE8464", // copper
  "#71AE6F", // moss
  "#AEB159", // olive
];

/**
 * Older palettes offered the state colours themselves. The backend shows such a stored colour as the
 * nearest swatch above when it reads the account (`migrate_account_color` in kvistcode-core's db.rs, kept in
 * step by a test). Reading never writes: the swatch is stored the next time the account is saved. The
 * browser mock uses this copy.
 */
export const LEGACY_ACCOUNT_COLORS: Readonly<Record<string, string>> = {
  "#4FC3F7": "#7B8FE0",
  "#F5B544": "#CE8464",
  "#3DDC97": "#4AB5AA",
  "#FF5C6C": "#DD88B5",
  "#A78BFA": "#C889D2",
};

export function migrateAccountColor(color: string): string {
  return LEGACY_ACCOUNT_COLORS[color.toUpperCase()] ?? color;
}
