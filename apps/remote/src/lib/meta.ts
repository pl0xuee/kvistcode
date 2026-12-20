import { confirmAction } from "./confirm";
import { waitingOnLimit } from "./resumes";
import type { Agent, AgentStatus, PermissionItem, PermissionOption, Provider, RemoteCustomAgent } from "./types";

export interface ProviderMeta {
  name: string;
  short: string;
  color: string;
}

export const CUSTOM_AGENT_COLOR = "#B39DDB";

// Built-in providers use the theme's colour tokens (styles/tokens.css), like the desktop, so they keep their contrast in light mode.
export const PROVIDERS: Record<Provider, ProviderMeta> = {
  claude: { name: "Claude", short: "Claude", color: "var(--claude)" },
  codex: { name: "ChatGPT (Codex)", short: "Codex", color: "var(--openai)" },
  grok: { name: "Grok", short: "Grok", color: "var(--grok)" },
  gemini: { name: "Gemini", short: "Gemini", color: "var(--gemini)" },
  opencode: { name: "OpenCode", short: "OpenCode", color: "var(--ok)" },
  cursor: { name: "Cursor", short: "Cursor", color: "var(--steel)" },
  local: { name: "Local model", short: "Local", color: "var(--accent)" },
  custom: { name: "Custom agent", short: "Agent", color: CUSTOM_AGENT_COLOR },
};

const HEX = /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i;

/** Identity (name, color, monogram letter) for an agent's provider. */
export function agentIdentity(agent: Pick<Agent, "provider" | "customAgentId">, customAgents: Record<string, RemoteCustomAgent>) {
  const provider: Provider = agent.provider in PROVIDERS ? agent.provider : "custom";
  const base = PROVIDERS[provider];
  if (provider === "custom") {
    const def = agent.customAgentId ? customAgents[agent.customAgentId] : undefined;
    const name = def?.name || base.name;
    return {
      provider,
      name,
      short: def?.name || base.short,
      color: def?.color && HEX.test(def.color) ? def.color : CUSTOM_AGENT_COLOR,
      letter: (def?.name.trim()[0] ?? "A").toUpperCase(),
    };
  }
  return { provider, name: base.name, short: base.short, color: base.color, letter: base.short[0] };
}

export function safeColor(color: string | null | undefined, fallback = "#7D8B99"): string {
  return color && HEX.test(color) ? color : fallback;
}

export interface StatusMeta {
  label: string;
  color: string;
  /** Animated (pulse + glow). */
  live: boolean;
}

export const STATUS: Record<AgentStatus, StatusMeta> = {
  // --live is the Working colour (styles/tokens.css): the accent, unless a theme's accent is near a state's hue.
  starting: { label: "Starting", color: "var(--live)", live: true },
  working: { label: "Working", color: "var(--live)", live: true },
  needs_permission: { label: "Needs you", color: "var(--warn)", live: true },
  idle: { label: "Idle", color: "var(--steel)", live: false },
  error: { label: "Error", color: "var(--err)", live: false },
  interrupted: { label: "Interrupted", color: "var(--violet)", live: false },
  stopped: { label: "Stopped", color: "var(--steel)", live: false },
};

export function statusMeta(status: AgentStatus): StatusMeta {
  return STATUS[status] ?? STATUS.idle;
}

const WAITING: StatusMeta = { label: "Waiting", color: "var(--warn)", live: false };

/** As statusMeta, but a turn that failed on a usage limit Kvistcode will continue reads "Waiting", not "Error". */
export function agentStatusMeta(agent: Pick<Agent, "status" | "rateLimited" | "limitResetsAt">): StatusMeta {
  return agent.status === "error" && waitingOnLimit(agent) ? WAITING : statusMeta(agent.status);
}

export function isBusy(status: AgentStatus) {
  return status === "working" || status === "starting" || status === "needs_permission";
}

export function isResumable(status: AgentStatus) {
  return status === "interrupted" || status === "stopped";
}

export function isAllow(o: PermissionOption) {
  return o.kind === "allow_once" || o.kind === "allow_always";
}

/**
 * The one-shot options, which are the only ones bound to the inbox's generic
 * "Allow"/"Deny" buttons and swipes (a swipe must never grant "always").
 */
export function allowOnce(item: PermissionItem): PermissionOption | null {
  return item.options.find((o) => o.kind === "allow_once") ?? null;
}

export function rejectOnce(item: PermissionItem): PermissionOption | null {
  return item.options.find((o) => o.kind === "reject_once") ?? null;
}

/** First allow option, preferring allow_once (timeline buttons show its real name). */
export function primaryAllow(item: PermissionItem): PermissionOption | null {
  return item.options.find((o) => o.kind === "allow_once") ?? item.options.find(isAllow) ?? null;
}

/** The option behind the big "Deny" button: first reject_once, else first reject. */
export function primaryReject(item: PermissionItem): PermissionOption | null {
  return (
    item.options.find((o) => o.kind === "reject_once") ?? item.options.find((o) => !isAllow(o)) ?? null
  );
}

export const isAlways = (o: PermissionOption) => o.kind === "allow_always" || o.kind === "reject_always";

/**
 * Swiping answers without looking at the details, so only allow it for small,
 * self-explanatory requests: no file changes, and a short one-line command.
 */
export function swipeable(item: PermissionItem): boolean {
  if (item.diffs.length || item.plan) return false;
  const cmd = item.command ?? "";
  return cmd.length <= 80 && !cmd.includes("\n");
}

/**
 * Codex's "Deny and stop" (`cancel`) is the one `reject_always` that isn't a
 * standing rule: it denies this request and ends the turn.
 */
export function isDenyAndStop(o: PermissionOption): boolean {
  return o.kind === "reject_always" && o.id === "cancel";
}

/** Confirm before an "always" answer (it changes future behaviour). */
export async function confirmOption(o: PermissionOption): Promise<boolean> {
  if (!isAlways(o)) return true;
  if (isDenyAndStop(o))
    return confirmAction({
      title: o.name,
      body: "This request is denied and the agent's current turn ends.",
      confirmLabel: "Deny and stop",
      destructive: true,
    });
  return confirmAction({
    title: o.name,
    body:
      o.kind === "allow_always"
        ? "The agent won't ask again for requests like this one in this session."
        : "Requests like this one will be denied without asking for the rest of this session.",
    confirmLabel: o.kind === "allow_always" ? "Always allow" : "Always deny",
    destructive: o.kind === "reject_always",
  });
}

export const OPTION_HINT: Record<PermissionOption["kind"], string> = {
  allow_once: "Allow this request only",
  allow_always: "Don't ask again for requests like this",
  reject_once: "Deny this request; the agent may try something else",
  reject_always: "Deny and don't ask again for requests like this",
};

/** What choosing this option does: by kind, except where the option's own id says more. */
export function optionHint(o: PermissionOption): string {
  return isDenyAndStop(o) ? "Deny and stop this turn" : OPTION_HINT[o.kind];
}

export const RESOLVED_LABEL: Record<PermissionOption["kind"], string> = {
  allow_once: "Allowed once",
  allow_always: "Always allowed",
  reject_once: "Denied",
  reject_always: "Always denied",
};

/**
 * The account's label (its plan or sign-in: "Claude Max 20x", "API key") to show under its name, or null when
 * there's none or it only repeats the name ("Cursor" / "Cursor", "Google" / "Google account",
 * "ChatGPT" / "Logged in using ChatGPT").
 */
export function accountNote(account: { name: string; label?: string | null }): string | null {
  const label = account.label?.trim();
  if (!label) return null;
  // "Google account" and "Logged in using ChatGPT" both just name the sign-in the name already says.
  const plain = (s: string) =>
    s
      .toLowerCase()
      .replace(/^logged in (?:using|with)\s+/, "")
      .replace(/\s+account$/, "")
      .trim();
  return plain(label) === plain(account.name) ? null : label;
}
