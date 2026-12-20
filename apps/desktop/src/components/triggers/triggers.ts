import type { Account, Provider, Trigger, TriggerSource } from "@/lib/types";

export const SOURCE_LABEL: Record<TriggerSource, string> = {
  github_ci: "GitHub: CI fails",
  github_mention: "GitHub: comment mention",
  webhook: "Webhook",
};

export const SOURCE_HELP: Record<TriggerSource, string> = {
  github_ci:
    "Starts an agent when a check fails on an open pull request in this project's GitHub repository. Needs the GitHub sign-in (gh). Checked every couple of minutes.",
  github_mention:
    "Starts an agent when a pull request or issue comment mentions the word below. Only comments from the repository's owners, members and collaborators count unless you allow others.",
  webhook:
    "Starts an agent when something sends a request to this trigger's private address (Linear, Sentry, a script). Needs the webhook listener below to be on.",
};

/**
 * The events a webhook trigger fires on when its filter is unset (`eventFilter: null`), by
 * sender; any other sender's events all count. Mirrors `default_event_filter` in the core.
 */
export const DEFAULT_EVENT_FILTER = {
  linear: ["Issue.create"],
  sentry: ["issue.created", "event_alert.triggered"],
} as const;

/** How a webhook trigger picks its events: `eventFilter` null, [] or a list. */
export type EventFilterMode = "defaults" | "all" | "custom";

export function eventFilterMode(filter: string[] | null | undefined): EventFilterMode {
  if (!filter) return "defaults";
  return filter.length === 0 ? "all" : "custom";
}

/** "Issue.create, Comment" → ["Issue.create", "Comment"]: commas or spaces between, no repeats. */
export function parseEventFilter(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter(Boolean))];
}

export const EVENT_FILTER_HELP: Record<EventFilterMode, string> = {
  defaults: `Linear: new issues (${DEFAULT_EVENT_FILTER.linear.join(", ")}). Sentry: new issues and alerts (${DEFAULT_EVENT_FILTER.sentry.join(", ")}). Anything else: every event.`,
  all: "Every request starts an agent, up to the daily limit.",
  custom: "Event types (Issue) or types with an action (Issue.create), separated by commas. Capitals don't matter. Other events are ignored.",
};

export function defaultAccount(accounts: Account[], provider: Provider): Account | undefined {
  const mine = accounts.filter((a) => a.provider === provider);
  return mine.find((a) => a.status?.loggedIn) ?? mine[0];
}

/** Blank trigger: isolated and asking, whatever the interactive defaults are. */
export function blankTrigger(accounts: Account[], recentProject: string | undefined): Trigger {
  return {
    id: "",
    name: "",
    enabled: true,
    source: "github_ci",
    provider: "claude",
    accountId: defaultAccount(accounts, "claude")?.id ?? "",
    projectPath: recentProject ?? "",
    prompt: "",
    worktree: true,
    model: null,
    customAgentId: null,
    baseRef: null,
    // Sent as null, not left out: a trigger without the field is an old one, which fires on every event.
    eventFilter: null,
    runWithoutAsking: false,
    keyword: "@kvistcode",
    allowOutsiders: false,
    auth: "hmac",
    dailyCap: 10,
    pathToken: "",
    createdAt: 0,
    updatedAt: 0,
    lastFiredAt: null,
    lastAgentId: null,
    lastError: null,
    lastPolledAt: null,
    firedDay: "",
    firedToday: 0,
    firedTotal: 0,
  };
}

/** A starting prompt for a source, with the event placed where the agent will read it. */
export function starterPrompt(source: TriggerSource): string {
  switch (source) {
    case "github_ci":
      return "CI is failing. Find the cause and fix it.\n\n{{event}}";
    case "github_mention":
      return "Someone asked for help in a comment. Do what they ask, within this project.\n\n{{event}}";
    case "webhook":
      return "Look into this event and propose a fix.\n\n{{event}}";
  }
}

/** Runs counted for today (the count is only valid for the day it was written). */
export function firedToday(t: Pick<Trigger, "firedDay" | "firedToday">, now = new Date()): number {
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  return t.firedDay === today ? t.firedToday : 0;
}

/** One-line description of how a webhook sender proves itself. */
export function authHelp(auth: Trigger["auth"]): string {
  return auth === "hmac"
    ? "Sign the raw request body with HMAC-SHA256 using the secret and send it as X-Hub-Signature-256: sha256=<hex> (X-Kvistcode-Signature, Linear-Signature and Sentry-Hook-Signature also work)."
    : "Send the secret as Authorization: Bearer <secret>.";
}

/** The line under the list when saved triggers came from a newer Kvistcode (null: none did). */
export function hiddenNote(hidden: number | undefined): string | null {
  if (!hidden || hidden < 1) return null;
  return hidden === 1
    ? "1 trigger was made by a newer version of Kvistcode and can't be shown here. It's kept, and comes back when you update."
    : `${hidden} triggers were made by a newer version of Kvistcode and can't be shown here. They're kept, and come back when you update.`;
}
