/**
 * Desktop commands the phone runs over `/api/invoke`: pushing, the pull request actions, renaming an
 * agent and sharing a live view. The headless server serves them all, the desktop app the phone's own few
 * (older ones none), so every control that needs one checks `useCan` first and stays hidden where it can't work.
 */
import { api, type BaseBranchStatus } from "./api";
import { activeBackend, handleAuthError, pushToast, sendPrompt, toastError } from "./controller";
import { loadPr } from "./phoneActions";
import { getState, setState, useStore } from "./store";
import type { Agent } from "./types";
import { isBusy } from "./meta";
import { parseDeviceList, type DeviceList } from "./devices";

/** Git and GitHub work (pushing, merging, gh) can take a while. */
const SLOW_MS = 120_000;

/** Whether this device may run every one of `commands`. */
export function canRun(invokable: readonly string[] | null, ...commands: string[]): boolean {
  return !!invokable && commands.every((c) => invokable.includes(c));
}

export function useCan(...commands: string[]): boolean {
  return useStore((s) => canRun(s.invokable, ...commands));
}

/**
 * Runs `command` with `args`, one at a time per `busyKey` (the key shows a spinner while it runs).
 * A failure is a toast titled `failTitle`; returns `{ value }` on success, null otherwise.
 */
export async function runCommand<T>(
  command: string,
  args: Record<string, unknown>,
  { busyKey, failTitle, slow = false }: { busyKey: string; failTitle: string; slow?: boolean },
): Promise<{ value: T } | null> {
  const b = activeBackend();
  if (!b || getState().busy[busyKey]) return null;
  setState((s) => ({ busy: { ...s.busy, [busyKey]: true } }));
  try {
    const value = await api.invoke<T>(b, command, args, slow ? { timeoutMs: SLOW_MS } : undefined);
    return { value };
  } catch (e) {
    if (!handleAuthError(e)) toastError(failTitle, e);
    return null;
  } finally {
    setState((s) => {
      const busy = { ...s.busy };
      delete busy[busyKey];
      return { busy };
    });
  }
}

const ok = (title: string, body: string | null = null, action?: { label: string; run: () => void }) =>
  pushToast({ tone: "ok", title, body, agentId: null, reason: null, duration: 5_000, action });

const openLink = (url: string) => () => void window.open(url, "_blank", "noopener,noreferrer");

/** The prompt the server builds for "Fix CI" / "Address review comments". */
interface PrPrompt {
  text: string;
  omitted?: number;
}

/** Asks the server for the failing checks (or the review comments) as a prompt, and sends it to the agent. */
export async function askAgentAbout(agent: Agent, what: "ci" | "review"): Promise<boolean> {
  const r =
    what === "ci"
      ? await runCommand<PrPrompt>("pr_fix_ci_prompt", { agentId: agent.id }, { busyKey: `pr-ask:${agent.id}`, failTitle: "Couldn't read the failing checks", slow: true })
      : await runCommand<PrPrompt>("pr_review_prompt", { agentId: agent.id }, { busyKey: `pr-ask:${agent.id}`, failTitle: "Couldn't read the review comments", slow: true });
  const text = r?.value && typeof r.value.text === "string" ? r.value.text.trim() : "";
  if (!r) return false;
  if (!text) {
    // Not a failure: the pull request is fine on this front.
    pushToast({
      tone: "info",
      title: what === "ci" ? "Nothing to fix" : "No comments to address",
      body: what === "ci" ? "No check is failing right now." : "The pull request has no open review comments.",
      agentId: null,
      reason: null,
      duration: 5_000,
    });
    return false;
  }
  // Behind the current turn while the agent works, like a message typed in the box.
  return sendPrompt(agent.id, text, [], undefined, isBusy(agent.status) ? "queue" : undefined);
}

export async function markPrReady(agentId: string): Promise<boolean> {
  const r = await runCommand<null>("pr_mark_ready", { agentId }, { busyKey: `pr-ready:${agentId}`, failTitle: "Couldn't mark it ready", slow: true });
  if (!r) return false;
  ok("Ready for review");
  void loadPr(agentId);
  return true;
}

export type MergeMethod = "squash" | "merge" | "rebase";

export const MERGE_METHODS: { value: MergeMethod; label: string; hint: string }[] = [
  { value: "squash", label: "Squash and merge", hint: "One commit on the base branch" },
  { value: "merge", label: "Merge commit", hint: "Keeps every commit, plus a merge commit" },
  { value: "rebase", label: "Rebase and merge", hint: "Replays the commits, no merge commit" },
];

/** What a fresh read of the PR says before merging: the commit a merge is pinned to. */
export interface MergeTarget {
  state: string;
  headSha: string | null;
  base: string | null;
}

/** Reads the PR from GitHub now (not the cached status): a merge is pinned to the head commit it names. */
export async function readMergeTarget(agentId: string): Promise<MergeTarget | null> {
  const r = await runCommand<{ state?: string; pr?: { state?: string; headSha?: string | null; base?: string | null } | null }>(
    "pr_status",
    { agentId, force: true },
    { busyKey: `pr-read:${agentId}`, failTitle: "Couldn't read the pull request", slow: true },
  );
  const pr = r?.value?.pr;
  if (!r || r.value?.state !== "ok" || !pr) return null;
  return { state: String(pr.state ?? ""), headSha: typeof pr.headSha === "string" && pr.headSha ? pr.headSha : null, base: pr.base ?? null };
}

export async function mergePr(agentId: string, method: MergeMethod, sha: string): Promise<boolean> {
  const r = await runCommand<string>("pr_merge", { agentId, method, sha }, { busyKey: `pr-merge:${agentId}`, failTitle: "Couldn't merge", slow: true });
  void loadPr(agentId);
  if (!r) return false;
  ok("Merged", typeof r.value === "string" ? r.value : null);
  return true;
}

/** Pushes the agent's branch, then opens a pull request for it (the server pushes first itself). */
export async function openPr(agent: Agent): Promise<boolean> {
  const r = await runCommand<string>(
    "create_pr",
    { agentId: agent.id, title: agent.title, body: "", base: null, draft: false },
    { busyKey: `pr-open:${agent.id}`, failTitle: "Couldn't open a pull request", slow: true },
  );
  if (!r) return false;
  const url = typeof r.value === "string" && /^https?:\/\//i.test(r.value) ? r.value : null;
  ok("Pull request opened", null, url ? { label: "View", run: openLink(url) } : undefined);
  void loadPr(agent.id);
  return true;
}

export async function pushAgentBranch(agent: Agent): Promise<boolean> {
  const r = await runCommand<string>("push_agent_branch", { agentId: agent.id }, { busyKey: `push:${agent.id}`, failTitle: "Couldn't push", slow: true });
  if (!r) return false;
  ok(`Pushed ${agent.branch ?? "the branch"}`, typeof r.value === "string" ? r.value : null);
  return true;
}

/** After "Commit & merge": publishes the base branch. Returns where it stands now, or null. */
export async function pushBaseBranch(agentId: string): Promise<BaseBranchStatus | null> {
  const r = await runCommand<BaseBranchStatus>("push_base_branch", { agentId }, { busyKey: `push-base:${agentId}`, failTitle: "Couldn't push", slow: true });
  return r?.value && typeof r.value.branch === "string" ? r.value : null;
}

/**
 * Sends again a message the stopped turn never read (its notice's Resend). A desktop app too old to do that gets
 * the text as a new message.
 */
export async function resendMessage(agentId: string, itemId: string): Promise<boolean> {
  if (!canRun(getState().invokable, "resend_message")) {
    const t = getState().timelines[agentId]?.items.find((i) => i.id === itemId);
    return t?.kind === "user_message" ? sendPrompt(agentId, t.text, [], undefined, "deliver") : false;
  }
  const r = await runCommand<boolean>("resend_message", { agentId, itemId }, { busyKey: `resend:${itemId}`, failTitle: "Couldn't send it again" });
  if (r && !r.value) ok("Already sent again");
  return !!r?.value;
}

/** Kvistcode won't continue this agent when its limit resets; the agent stays as it is. */
export async function cancelLimitResume(agentId: string): Promise<boolean> {
  const r = await runCommand<unknown>("cancel_limit_resume", { agentId }, { busyKey: `limit-cancel:${agentId}`, failTitle: "Couldn't change that" });
  if (!r) return false;
  ok("It won't resume by itself", "Resume it when you're ready.");
  return true;
}

/** Drops one of the automatic review's findings. */
export async function dismissFinding(agentId: string, findingId: string): Promise<boolean> {
  const r = await runCommand<unknown>("dismiss_auto_review_finding", { agentId, findingId }, { busyKey: `finding:${findingId}`, failTitle: "Couldn't dismiss it" });
  return !!r;
}

/** Sends findings (all of them when `findingIds` is empty) to the agent to fix, as its next prompt. */
export async function sendFindings(agentId: string, findingIds: string[]): Promise<boolean> {
  const key = findingIds.length === 1 ? `finding:${findingIds[0]}` : `findings:${agentId}`;
  const r = await runCommand<unknown>("send_auto_review_findings", { agentId, findingIds }, { busyKey: key, failTitle: "Couldn't send it to the agent" });
  if (!r) return false;
  ok(findingIds.length === 1 ? "Sent to the agent" : "Findings sent to the agent");
  return true;
}

/** Renames the agent; the new title arrives with the agent's next update. */
export async function renameAgent(agentId: string, title: string): Promise<boolean> {
  const r = await runCommand<null>("rename_agent", { agentId, title }, { busyKey: `rename:${agentId}`, failTitle: "Couldn't rename it" });
  return !!r;
}

/** How long a share link works: the hours the server accepts. */
export const SHARE_HOURS: { hours: number; label: string }[] = [
  { hours: 1, label: "1 hour" },
  { hours: 24, label: "1 day" },
  { hours: 24 * 7, label: "7 days" },
];

export interface ShareLink {
  id: string;
  agentId: string;
  /** Only present right after it is created (the server keeps just a hash). */
  url: string | null;
  createdAt: number;
  expiresAt: number;
}

/** A read-only link to watch this agent live. */
export async function createShareLink(agentId: string, hours: number): Promise<ShareLink | null> {
  const r = await runCommand<ShareLink>("create_share_link", { agentId, hours }, { busyKey: `share:${agentId}`, failTitle: "Couldn't create a link" });
  return r?.value?.url ? r.value : null;
}

export async function revokeShareLink(id: string): Promise<boolean> {
  const r = await runCommand<null>("revoke_share_link", { id }, { busyKey: `share-revoke:${id}`, failTitle: "Couldn't stop sharing" });
  if (!r) return false;
  ok("Link turned off", "Anyone who has it can't watch any more.");
  return true;
}

/** The paired devices (`remote_status`), read quietly: null when it can't (the section then stays as it was). */
export async function loadDevices(): Promise<DeviceList | null> {
  const b = activeBackend();
  if (!b) return null;
  try {
    return parseDeviceList(await api.invoke(b, "remote_status", {}));
  } catch (e) {
    handleAuthError(e);
    return null;
  }
}

/** Signs one other device out at once (`remote_revoke_device`, full access only). Returns the list after, or null when it failed (a toast says why). */
export async function revokeDevice(id: string): Promise<DeviceList | null> {
  const r = await runCommand<unknown>("remote_revoke_device", { id }, { busyKey: `revoke:${id}`, failTitle: "Couldn't sign the device out" });
  return r ? parseDeviceList(r.value) : null;
}
