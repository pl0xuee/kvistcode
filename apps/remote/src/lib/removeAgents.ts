/**
 * Deleting agents and clearing out a project, with the confirmations the desktop app asks for:
 * first "Delete agent?", then "Delete anyway?" when its worktree holds unsaved work.
 */
import { ApiError, api } from "./api";
import { isBusy } from "./meta";
import { confirmAction } from "./confirm";
import { activeBackend, deleteAgent, handleAuthError, pushToast, toastError } from "./controller";
import { planProjectAction, projectConfirm, projectOutcome, unsavedDetail, type ProjectAction } from "./projectActions";
import { getState, setState } from "./store";
import type { Agent } from "./types";

/** "Delete" on one agent: asks, deletes, and asks again before discarding unsaved work. */
export async function confirmDeleteAgent(agent: Agent): Promise<boolean> {
  const ok = await confirmAction({
    title: "Delete agent?",
    body: `“${agent.title}” and its history will be removed from Kvistcode.${
      agent.worktree ? " Its worktree goes too; if it has unsaved work, you'll be asked first." : ""
    }`,
    confirmLabel: "Delete",
    destructive: true,
  });
  if (!ok) return false;
  const r = await deleteAgent(agent.id);
  if (r.outcome !== "unsaved") return r.outcome === "deleted";
  return forceDelete([agent], r.message);
}

/** Asks before discarding unsaved work, then deletes anyway. */
async function forceDelete(agents: readonly Agent[], message?: string): Promise<boolean> {
  const one = agents.length === 1;
  const names = agents.map((a) => `“${a.title}”`).join(", ");
  const ok = await confirmAction({
    title: one ? `“${agents[0].title}” has unsaved work` : `${agents.length} agents have unsaved work`,
    body: message
      ? unsavedDetail(message)
      : one
        ? `${names} has uncommitted or unmerged work in its worktree. Delete anyway to discard it.`
        : `${names} have uncommitted or unmerged work in their worktrees. Delete anyway to discard it.`,
    confirmLabel: "Delete anyway",
    destructive: true,
  });
  if (!ok) return false;
  let all = true;
  for (const a of agents) all = (await deleteAgent(a.id, true)).outcome === "deleted" && all;
  return all;
}

const unauthorized = (e: unknown) => e instanceof ApiError && e.isUnauthorized;

/** "Archive all agents" / "Delete all agents" on a project heading. */
export async function runProjectAction(action: ProjectAction, project: string, agents: readonly Agent[]) {
  const plan = planProjectAction(agents, action);
  if (!plan.targets.length) {
    pushToast({
      tone: "info",
      title: "Nothing to do",
      body: plan.working.length ? "Agents in the middle of a turn are left alone." : null,
      agentId: null,
      reason: null,
      duration: 4_000,
    });
    return;
  }
  if (!(await confirmAction({ ...projectConfirm(action, project, plan), destructive: action === "delete" }))) return;

  const kept: Agent[] = [];
  let done = 0;
  let failed = 0;
  let firstError: unknown = null;
  // One at a time: worktree removals in the same repository would trip over git's locks.
  for (const a of plan.targets) {
    // An agent that started a turn while the question was open is left alone, as promised.
    const now = getState().agents[a.id];
    if (now && isBusy(now.status)) continue;
    if (action === "archive") {
      try {
        const b = activeBackend();
        if (!b) throw new ApiError(0, null);
        await api.archive(b, a.id, true);
        setState((s) => (s.agents[a.id] ? { agents: { ...s.agents, [a.id]: { ...s.agents[a.id], archived: true } } } : {}));
        done++;
      } catch (e) {
        if (handleAuthError(e)) return;
        failed++;
        firstError ??= e;
      }
      continue;
    }
    const r = await deleteAgent(a.id, false, true);
    if (r.outcome === "deleted") done++;
    else if (r.outcome === "unsaved") kept.push(a);
    else {
      if (unauthorized(r.error)) return;
      failed++;
      firstError ??= r.error;
    }
  }
  if (!done && !kept.length) {
    toastError(action === "archive" ? "Couldn't archive the agents" : "Couldn't delete the agents", firstError);
    return;
  }
  pushToast({
    tone: kept.length || failed ? "warn" : "info",
    title: projectOutcome(action, done, kept, failed),
    body: null,
    agentId: null,
    reason: null,
    duration: kept.length ? 12_000 : 5_000,
    action: kept.length ? { label: "Delete anyway", run: () => void forceDelete(kept) } : undefined,
  });
}
