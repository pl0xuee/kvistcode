import { create } from "zustand";
import { agentDerived } from "@/components/agent/derived";
import { api } from "@/lib/api";
import {
  ALERT_RECHECK_RETRIES,
  ALERT_RECHECK_RETRY_MS,
  ALERT_SETTLE_MS,
  NotifiedRuns,
  workflowFinishedDetail,
} from "@/lib/finishedAlert";
import { isBusy, isSubagentLive, SUBAGENT_TICK_MS } from "@/lib/agents";
import {
  backgroundActive,
  backgroundDetail,
  backgroundPill,
  backgroundShort,
  backgroundOf,
  computeBackground,
  needsWatch,
  TASK_MAX_AGE_MS,
  tasksRunning,
  NO_BACKGROUND,
  setBackgroundWork,
  type BackgroundWork,
} from "@/lib/background";
import { DONE_META, LIMITED_META, STATUS, type StatusMeta } from "@/lib/providers";
import type { Agent, AgentStatus, BackgroundTasks } from "@/lib/types";
import {
  forgetWorkflowsOf,
  pollWorkflowNow,
  recheckWorkflow,
  useWorkflows,
  watchWorkflow,
  workflowKey,
  type WorkflowCall,
} from "@/lib/workflows";
import { shownInAgentsView } from "@/lib/helpers";
import { onAgentRemoved, useApp } from "./app";
import { useIsDone } from "./completion";
import { useUi } from "./ui";

/**
 * Background work per agent (see lib/background.ts), kept up to date by `installBackgroundTracker`
 * for every agent, selected or not. Rows and tiles just read their entry: no timers or scans per row.
 */
export const useBackgroundStore = create<{
  byAgent: Record<string, BackgroundWork>;
  /** Agents with background work, a new set only when membership changes. */
  active: ReadonlySet<string>;
  /** When all of an agent's background work ended after its turn did ("· background work finished"). */
  finishedAt: Record<string, number>;
}>(() => ({ byAgent: {}, active: new Set(), finishedAt: {} }));

export const useBackground = (agentId: string): BackgroundWork =>
  useBackgroundStore((s) => s.byAgent[agentId] ?? NO_BACKGROUND);

export const useBackgroundIds = () => useBackgroundStore((s) => s.active);

/** What an agent's status reads as, once background work is taken into account. */
export interface StatusView {
  done: boolean;
  meta: StatusMeta;
  /** The status to draw the dot with ("working" while only background work runs). */
  dot: AgentStatus;
  bg: BackgroundWork;
  /** The turn has ended but background work is still running. */
  background: boolean;
  /** Longer wording for a tooltip (null: nothing to add). */
  detail: string | null;
  /** Header pill text: names what finished and what did not. */
  pill: string;
  /** Stopped on a usage limit: drawn amber as "Rate limited", not as a red "Error". */
  limited: boolean;
}

/** Pure part of `useStatusView`. */
export function statusView(agent: Agent, marked: boolean, bg: BackgroundWork): StatusView {
  const idle = agent.status === "idle";
  const background = idle && backgroundActive(bg);
  const done = idle && !background && (marked || agent.unread);
  if (background) {
    return {
      done: false,
      meta: { label: backgroundShort(bg), colorVar: "var(--accent)", live: true },
      dot: "working",
      bg,
      background,
      detail: backgroundDetail(bg),
      pill: backgroundPill(bg),
      limited: false,
    };
  }
  const limited = agent.rateLimited && agent.status === "error";
  const meta = limited ? LIMITED_META : done ? DONE_META : STATUS[agent.status];
  return { done, meta, dot: agent.status, bg, background, detail: null, pill: meta.label, limited };
}

/** Done / working / idle for one agent, with background work counted as working. */
export function useStatusView(agent: Agent): StatusView {
  const done = useIsDone(agent);
  const bg = useBackground(agent.id);
  return statusView(agent, done, bg);
}

// ---- tracker ------------------------------------------------------------------------------------

/**
 * While the window is blurred the shared poller rests; a run already known to be running is still
 * checked this often so the "everything finished" alert can reach someone who stepped away. 0 turns it off.
 */
export const BLURRED_CHECK_MS = 30_000;
/** How often background commands, helpers and monitors known to be running are re-read (window focused). */
export const TASK_POLL_MS = 10_000;
/** A changed timeline is read at most this often for them (streamed items arrive in bursts). */
const TASK_ASK_DEBOUNCE_MS = 800;
/** `tasksAskedFor` marker: asked before the agent's timeline was loaded. */
const UNLOADED = "\0unloaded";

const bucketNow = () => Math.floor(Date.now() / SUBAGENT_TICK_MS) * SUBAGENT_TICK_MS;
const blurred = () => document.documentElement.dataset.window === "blurred" || document.hidden;

/** Said to the user only when they aren't looking at the agent. */
function watching(agentId: string): boolean {
  const ui = useUi.getState();
  return ui.view === "agents" && ui.windowFocused && shownInAgentsView(useApp.getState().agents, agentId, ui);
}

/**
 * Keeps `useBackgroundStore` current. Reads each agent's launched Workflow runs (joining the shared
 * poller only for runs not yet finished, and only while the window is focused), the background
 * commands, helpers and monitors an idle agent started (`background_tasks`, re-read every
 * TASK_POLL_MS while some run, BLURRED_CHECK_MS while the window is blurred) and its background
 * sub-agents. Work is per agent whose items or status changed; the sub-agent timer runs while some
 * agent has background sub-agents (their rules are time based), and not while the window is blurred.
 */
export function installBackgroundTracker(): () => void {
  /** `agentId\0toolCallId` → leave the shared poller. */
  const joined = new Map<string, () => void>();
  const callsOf = new Map<string, string[]>();
  let timer: ReturnType<typeof setInterval> | null = null;
  let awayTimer: ReturnType<typeof setInterval> | null = null;
  let prevAgents = useApp.getState().agents;
  let prevItems = useApp.getState().items;
  // "Everything finished" alerts: only for runs seen running in this session, once per run (kept across
  // restarts), and only once a run has stayed finished for a minute (a quiet spell is not the end).
  const notified = new NotifiedRuns();
  const seenRunning = new Set<string>();
  const settling = new Map<string, ReturnType<typeof setTimeout>>();
  // Background tasks: the core's latest answer per idle agent, the timeline it was asked for, and
  // the helpers it judges (kept out of the sub-agent guesswork so nothing is counted twice).
  const tasksOf = new Map<string, BackgroundTasks>();
  const tasksAskedFor = new Map<string, unknown>();
  const helperCalls = new Map<string, ReadonlySet<string>>();
  const asking = new Map<string, ReturnType<typeof setTimeout>>();
  let taskTimer: ReturnType<typeof setInterval> | null = null;
  let lastAwayTaskPoll = 0;

  const leave = (key: string) => {
    joined.get(key)?.();
    joined.delete(key);
  };

  function forget(id: string) {
    for (const tc of callsOf.get(id) ?? []) leave(workflowKey(id, tc));
    callsOf.delete(id);
    forgetTasks(id);
  }

  function forgetTasks(id: string) {
    clearTimeout(asking.get(id));
    asking.delete(id);
    tasksOf.delete(id);
    tasksAskedFor.delete(id);
    helperCalls.delete(id);
  }

  /** Asks the core which of the agent's background tasks still run; the answer re-counts the agent. */
  function askTasks(id: string, delay = TASK_ASK_DEBOUNCE_MS) {
    if (asking.has(id)) return;
    asking.set(
      id,
      setTimeout(() => {
        void (async () => {
          let answer: BackgroundTasks | null = null;
          try {
            answer = await api.backgroundTasks(id);
          } catch {
            // Unreadable: claim nothing (the sub-agent guesswork stays as it was).
          }
          if (!asking.has(id)) return; // forgotten meanwhile (busy, stopped, removed)
          asking.delete(id);
          const agent = useApp.getState().agents[id];
          if (!answer || !agent || agent.status !== "idle") return;
          tasksOf.set(id, answer);
          recompute(id);
        })();
      }, delay),
    );
  }

  function recompute(id: string) {
    const s = useApp.getState();
    const agent = s.agents[id];
    if (!agent || agent.archived || !isSubagentLive(agent.status)) {
      forget(id);
      commit(id, NO_BACKGROUND, agent);
      return;
    }
    const items = s.items[id];
    // Timelines are loaded on demand: a working agent's is fetched now (so a workflow it launches is
    // seen even if nobody opened it); an idle one that was never loaded has nothing known.
    if (!items) {
      if (isBusy(agent)) void s.ensureItems(id);
      // Background tasks are read by the core from the stored timeline: an idle agent active in the
      // last 12 hours is asked once without loading its timeline (and polled while something runs).
      else if (agent.status === "idle" && agent.running && Date.now() - agent.lastActivityAt < TASK_MAX_AGE_MS) {
        if (!tasksAskedFor.has(id)) {
          tasksAskedFor.set(id, UNLOADED);
          askTasks(id);
        }
        const tasks = tasksOf.get(id);
        if (tasks) commit(id, backgroundOf(0, 0, 0, 0, tasks), agent, false);
      }
      return;
    }
    const d = agentDerived(id, items, isBusy(agent), { now: bucketNow(), live: true });
    const entries = useWorkflows.getState().byKey;
    // Join the shared poller for runs that may still be going; leave those that finished.
    const want = new Set<string>();
    for (const c of d.workflows) {
      const key = workflowKey(id, c.toolCallId);
      if (needsWatch(entries[key])) {
        want.add(key);
        if (!joined.has(key)) joined.set(key, watchWorkflow(id, c.toolCallId));
      }
    }
    for (const tc of callsOf.get(id) ?? []) {
      const key = workflowKey(id, tc);
      if (!want.has(key)) leave(key);
    }
    callsOf.set(
      id,
      d.workflows.map((c) => c.toolCallId),
    );
    // Background commands, helpers and monitors: only an idle agent's (a working one is simply working).
    if (agent.status === "idle" && d.taskLaunches.length > 0) {
      const key = `${agent.status}\0${d.taskLaunches.map((l) => l.toolCallId).join(",")}`;
      if (tasksAskedFor.get(id) !== key) {
        tasksAskedFor.set(id, key);
        askTasks(id);
      }
      helperCalls.set(id, new Set(d.taskLaunches.filter((l) => l.kind === "helper").map((l) => l.toolCallId)));
    } else if (tasksAskedFor.has(id) || tasksOf.has(id)) forgetTasks(id);
    const tasks = tasksOf.get(id) ?? null;
    const judged = tasks ? helperCalls.get(id) : undefined;
    const subs = d.subagents.filter(
      (r) => r.background && r.state === "running" && !judged?.has(r.toolCallId),
    ).length;
    const ended = d.workflows.some((c) => entries[workflowKey(id, c.toolCallId)]?.progress?.state === "finished");
    const endedCalls = d.workflows.filter((c) => {
      const key = workflowKey(id, c.toolCallId);
      const state = entries[key]?.progress?.state;
      if (state === "running") seenRunning.add(key);
      return state === "finished" && seenRunning.has(key) && !notified.has(key);
    });
    commit(id, computeBackground(id, d.workflows, entries, subs, tasks), agent, ended, endedCalls);
  }

  function commit(
    id: string,
    next: BackgroundWork,
    agent: Agent | undefined,
    ended = false,
    endedCalls: WorkflowCall[] = [],
  ) {
    const st = useBackgroundStore.getState();
    const before = st.byAgent[id] ?? NO_BACKGROUND;
    const patch: Partial<ReturnType<typeof useBackgroundStore.getState>> = {};
    if (before !== next) {
      const byAgent = { ...st.byAgent };
      if (next === NO_BACKGROUND) delete byAgent[id];
      else byAgent[id] = next;
      patch.byAgent = byAgent;
      if (backgroundActive(before) !== backgroundActive(next)) {
        const active = new Set(st.active);
        if (backgroundActive(next)) active.add(id);
        else active.delete(id);
        patch.active = active;
        setBackgroundWork(id, backgroundActive(next));
      }
    }
    // A new turn (the agent is busy again) clears the "background work finished" note.
    if (agent && isBusy(agent) && st.finishedAt[id] !== undefined) {
      const finishedAt = { ...st.finishedAt };
      delete finishedAt[id];
      patch.finishedAt = finishedAt;
    }
    // The last known work ended while the agent sat idle: say so (and tell the user, if away).
    if (ended && before.workflows > 0 && !backgroundActive(next) && agent?.status === "idle") {
      patch.finishedAt = { ...(patch.finishedAt ?? st.finishedAt), [id]: Date.now() };
      for (const call of endedCalls) settleAlert(id, call);
    } else if (tasksRunning(before) > 0 && !backgroundActive(next) && agent?.status === "idle" && tasksOf.has(id)) {
      // The core says its background commands / helpers have ended.
      patch.finishedAt = { ...(patch.finishedAt ?? st.finishedAt), [id]: Date.now() };
    }
    if (Object.keys(patch).length > 0) useBackgroundStore.setState(patch);
    syncTimer();
  }

  /** Announces `call` once it has stayed finished for a minute, if the user isn't looking at the agent. */
  function settleAlert(id: string, call: WorkflowCall, retries = ALERT_RECHECK_RETRIES) {
    const key = workflowKey(id, call.toolCallId);
    if (retries === ALERT_RECHECK_RETRIES && (settling.has(key) || notified.has(key))) return;
    settling.set(
      key,
      setTimeout(
        () => {
          void (async () => {
            // Finished is final for the poller, so ask afresh: a run that moved again is not the end.
            const progress = await recheckWorkflow(id, call.toolCallId);
            settling.delete(key);
            // The read itself failed (a hiccup, not an answer): try again a few times before giving up the alert.
            if (!progress && retries > 0 && !notified.has(key)) return settleAlert(id, call, retries - 1);
            const agent = useApp.getState().agents[id];
            if (!agent || agent.status !== "idle" || progress?.state !== "finished" || notified.has(key)) return;
            notified.add(key);
            if (watching(id)) return;
            const item = useApp.getState().items[id]?.find((i) => i.id === call.itemId);
            const description = item?.kind === "tool_call" ? (item.subagent?.description ?? null) : null;
            const detail = workflowFinishedDetail(description, progress.agents, agent.lastMessage);
            api.backgroundFinished(id, progress.agents.length || null, detail).catch(() => {});
          })();
        },
        retries === ALERT_RECHECK_RETRIES ? ALERT_SETTLE_MS : ALERT_RECHECK_RETRY_MS,
      ),
    );
  }

  function syncTimer() {
    const all = Object.values(useBackgroundStore.getState().byAgent);
    const need = all.some((b) => b.subagents > 0);
    if (need && !timer) timer = setInterval(tick, SUBAGENT_TICK_MS);
    else if (!need && timer) {
      clearInterval(timer);
      timer = null;
    }
    const tasks = [...tasksOf.values()].some((t) => t.commands + t.helpers + t.monitors > 0);
    if (tasks && !taskTimer) taskTimer = setInterval(pollTasks, TASK_POLL_MS);
    else if (!tasks && taskTimer) {
      clearInterval(taskTimer);
      taskTimer = null;
    }
    const away = BLURRED_CHECK_MS > 0 && all.some((b) => b.workflows > 0);
    if (away && !awayTimer) awayTimer = setInterval(checkAway, BLURRED_CHECK_MS);
    else if (!away && awayTimer) {
      clearInterval(awayTimer);
      awayTimer = null;
    }
  }

  // Blurred: read the runs known to be running (the shared poller is resting); the reports land in
  // useWorkflows and recompute the agent like any other.
  function checkAway() {
    if (!blurred()) return;
    for (const [id, tcs] of callsOf)
      for (const tc of tcs)
        if (useWorkflows.getState().byKey[workflowKey(id, tc)]?.progress?.state === "running") pollWorkflowNow(id, tc);
  }

  // Re-read the agents whose background tasks were running; blurred, only every BLURRED_CHECK_MS.
  function pollTasks() {
    if (blurred()) {
      if (BLURRED_CHECK_MS <= 0 || Date.now() - lastAwayTaskPoll < BLURRED_CHECK_MS) return;
      lastAwayTaskPoll = Date.now();
    }
    for (const [id, t] of tasksOf) if (t.commands + t.helpers + t.monitors > 0) askTasks(id, 0);
  }

  // Sub-agents expire by the clock; re-judge only the agents that have some.
  function tick() {
    if (blurred()) return;
    for (const [id, b] of Object.entries(useBackgroundStore.getState().byAgent)) if (b.subagents > 0) recompute(id);
  }

  // Deferred: useWindowActivity clears the "blurred" marker on this same focus event, and
  // listener order is not guaranteed.
  let wakeTimer: ReturnType<typeof setTimeout> | undefined;
  const onWake = () => {
    clearTimeout(wakeTimer);
    wakeTimer = setTimeout(() => {
      if (!blurred()) tick();
    }, 0);
  };
  window.addEventListener("focus", onWake);

  const offApp = useApp.subscribe((s) => {
    if (s.agents === prevAgents && s.items === prevItems) return;
    const agents = s.agents;
    const items = s.items;
    for (const id of Object.keys(agents)) {
      if (
        items[id] !== prevItems[id] ||
        agents[id]?.status !== prevAgents[id]?.status ||
        agents[id]?.archived !== prevAgents[id]?.archived
      )
        recompute(id);
    }
    for (const id of Object.keys(prevAgents)) if (!agents[id]) recompute(id);
    prevAgents = agents;
    prevItems = items;
  });

  // An agent deleted for real takes its reports and its "Everything finished" note with it (a pending,
  // undoable delete keeps them: Undo needs them back).
  const offRemoved = onAgentRemoved((id) => {
    forget(id);
    forgetWorkflowsOf(id);
    const st = useBackgroundStore.getState();
    if (st.finishedAt[id] === undefined) return;
    const { [id]: _gone, ...finishedAt } = st.finishedAt;
    useBackgroundStore.setState({ finishedAt });
  });

  // A report arrived: re-count the agents whose runs it belongs to.
  const offWf = useWorkflows.subscribe((s, p) => {
    if (s.byKey === p.byKey) return;
    for (const id of [...callsOf.keys()]) recompute(id);
  });

  for (const id of Object.keys(prevAgents)) recompute(id);

  return () => {
    offApp();
    offWf();
    offRemoved();
    window.removeEventListener("focus", onWake);
    clearTimeout(wakeTimer);
    if (timer) clearInterval(timer);
    if (awayTimer) clearInterval(awayTimer);
    if (taskTimer) clearInterval(taskTimer);
    for (const id of [...asking.keys()]) forgetTasks(id);
    tasksOf.clear();
    tasksAskedFor.clear();
    for (const key of [...joined.keys()]) leave(key);
    callsOf.clear();
    for (const t of settling.values()) clearTimeout(t);
    settling.clear();
    useBackgroundStore.setState({ byAgent: {}, active: new Set(), finishedAt: {} });
  };
}
