/**
 * Owner actions the phone gained after the controller was written: answering a spending-limit hold, the PR/CI
 * chip, conversation search and "How agents report". Same pattern as the controller's (busy flags, toasts on
 * failure, a 401 means the device was unpaired), kept in their own module.
 */
import type { HoldChoice } from "./budgetHold";
import { api, ApiError } from "./api";
import { activeBackend, handleAuthError, toastError } from "./controller";
import { getState, setState } from "./store";
import type { Agent, RemoteAccount, ResponseStyle, SearchResults } from "./types";
import { parseBudget, parseUsage } from "./usage";
import { hw } from "./host";

/** The agent as it should look once the server has taken `choice` (its own update follows and wins). */
export function heldAfter(agent: Agent, choice: HoldChoice): Agent {
  if (choice.action === "stop") return { ...agent, budgetHold: null, queue: [], queuedPrompts: 0, queuePaused: false, acknowledgedAt: Date.now() };
  return { ...agent, budgetHold: null, queuePaused: false };
}

/** Raise the limit, continue for one turn, or stop. Returns whether the server took it. */
export async function resolveBudgetHold(agentId: string, choice: HoldChoice): Promise<boolean> {
  const b = activeBackend();
  const key = `budget:${agentId}`;
  if (!b || getState().busy[key]) return false;
  setState((s) => ({ busy: { ...s.busy, [key]: true } }));
  try {
    await api.budget(b, agentId, choice);
    setState((s) => (s.agents[agentId] ? { agents: { ...s.agents, [agentId]: heldAfter(s.agents[agentId], choice) } } : {}));
    return true;
  } catch (e) {
    if (!handleAuthError(e)) toastError(choice.action === "raise" ? "Couldn't raise the limit" : choice.action === "stop" ? "Couldn't stop the agent" : "Couldn't continue", e);
    return false;
  } finally {
    setState((s) => {
      const busy = { ...s.busy };
      delete busy[key];
      return { busy };
    });
  }
}

/** Agents whose PR status is being fetched, so a refresh doesn't start a second request. */
const prInFlight = new Set<string>();

/** Fetches the PR/CI status of an agent's branch into the store. Quiet: a failure keeps the last status. */
export async function loadPr(agentId: string): Promise<void> {
  const b = activeBackend();
  if (!b || prInFlight.has(agentId)) return;
  prInFlight.add(agentId);
  try {
    const snap = await api.pr(b, agentId);
    if (snap && typeof snap.state === "string") setState((s) => ({ prs: { ...s.prs, [agentId]: snap } }));
  } catch (e) {
    handleAuthError(e);
  } finally {
    prInFlight.delete(agentId);
  }
}

let usageInFlight = false;

/**
 * Reads every account's usage and today's totals for the Usage screen. The computer answers from what it
 * already holds, so this asks no provider anything. Quiet: a failure keeps what is shown.
 */
export async function loadUsage(): Promise<void> {
  const b = activeBackend();
  if (!b || usageInFlight || getState().session?.scope !== "owner") return;
  usageInFlight = true;
  const days = getState().usageDays;
  try {
    const snap = await api.usage(b, days);
    if (activeBackend() !== b || !snap || !Array.isArray(snap.accounts)) return;
    setState((s) => {
      const accounts = { ...s.accounts };
      for (const a of snap.accounts as RemoteAccount[]) {
        if (!a || typeof a.id !== "string") continue;
        accounts[a.id] = { ...accounts[a.id], ...a, usage: parseUsage(a.usage) };
      }
      return {
        accounts,
        budget: parseBudget(snap.budget),
        usageAt: Date.now(),
        usageUnsupported: false,
        usageHistory: Array.isArray(snap.history) ? { days, rows: snap.history } : null,
      };
    });
  } catch (e) {
    if (handleAuthError(e)) return;
    // An older Kvistcode on the computer has no such page: say so instead of showing empty meters.
    if (e instanceof ApiError && (e.status === 404 || e.status === 405)) setState({ usageUnsupported: true });
  } finally {
    usageInFlight = false;
  }
  // The period changed while this read was out: read the new one.
  if (getState().usageDays !== days && activeBackend() === b) void loadUsage();
}

/** Picks the period the Usage screen shows spend for, and reads it. */
export function setUsageDays(days: number): void {
  if (getState().usageDays === days) return;
  setState({ usageDays: days });
  void loadUsage();
}

/** "Check again" on an account: asks its tool whether it's signed in now, and shows the answer. */
export async function checkAccount(accountId: string): Promise<void> {
  const b = activeBackend();
  const key = `check:${accountId}`;
  if (!b || getState().busy[key]) return;
  setState((s) => ({ busy: { ...s.busy, [key]: true } }));
  try {
    const a = await api.checkAccount(b, accountId);
    if (activeBackend() !== b || !a || typeof a.id !== "string") return;
    setState((s) => ({ accounts: { ...s.accounts, [a.id]: { ...s.accounts[a.id], ...a, usage: parseUsage(a.usage) } } }));
  } catch (e) {
    if (!handleAuthError(e)) {
      // An older Kvistcode has no such route (a missing account says so itself).
      const old = e instanceof ApiError && (e.status === 405 || (e.status === 404 && !e.serverMessage));
      toastError("Couldn't check the account", old ? new Error(hw("Update Kvistcode on your computer to check accounts from here.")) : e);
    }
  } finally {
    setState((s) => {
      const busy = { ...s.busy };
      delete busy[key];
      return { busy };
    });
  }
}

/** Searches every conversation. Throws on failure; the search box shows it. */
export async function searchConversations(query: string): Promise<SearchResults> {
  const b = activeBackend();
  if (!b) throw new Error("Not connected");
  try {
    return await api.search(b, query);
  } catch (e) {
    handleAuthError(e);
    throw e;
  }
}

/** "How agents report". Shown at once; put back if the server refuses. */
export async function setResponseStyle(style: ResponseStyle): Promise<void> {
  const b = activeBackend();
  const before = getState().responseStyle;
  if (!b || before === null || before === style) return;
  setState({ responseStyle: style });
  try {
    await api.setResponseStyle(b, style);
  } catch (e) {
    setState({ responseStyle: before });
    if (!handleAuthError(e)) toastError("Couldn't save the setting", e);
  }
}

/**
 * Sets (or with `null`, removes) the daily spending limit, then reads usage again so the
 * Today card shows it. Returns whether the server took it; a refusal shows as a toast.
 */
export async function setDailyBudget(usd: number | null): Promise<boolean> {
  const b = activeBackend();
  if (!b || getState().busy["daily-budget"]) return false;
  setState((s) => ({ busy: { ...s.busy, "daily-budget": true } }));
  try {
    await api.setDailyBudget(b, usd);
    // Shown at once; the usage read that follows brings the matching level.
    setState((s) => (s.budget ? { budget: { ...s.budget, dailyBudgetUsd: usd } } : {}));
    await loadUsage();
    return true;
  } catch (e) {
    if (!handleAuthError(e)) {
      const old = e instanceof ApiError && e.status === 404;
      toastError("Couldn't save the limit", old ? new Error(hw("Update Kvistcode on your computer to set it from here.")) : e);
    }
    return false;
  } finally {
    setState((s) => {
      const busy = { ...s.busy };
      delete busy["daily-budget"];
      return { busy };
    });
  }
}
