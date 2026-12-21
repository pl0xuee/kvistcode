import { toast } from "sonner";
import { api, onKvistcodeEvent } from "@/lib/api";
import { host } from "@/lib/host";
import { onServerFirstConnect, onServerResync } from "@/lib/server/transport";
import { shownInAgentsView, tileNeighbour } from "@/lib/helpers";
import { publishScheduleEvent } from "@/lib/scheduleEvents";
import { TURN_ONLY_PREFIX } from "@/lib/background";
import { isResumedBody } from "@/lib/limitResume";
import { routeTerminalExit, routeTerminalOutput } from "@/lib/terminal-bus";
import { switchAccount, switchCandidates } from "@/lib/actions";
import type { Agent, KvistcodeEvent } from "@/lib/types";
import { errorMessage } from "@/lib/utils";
import { formatBytes } from "@/lib/format";
import { useApp } from "./app";
import { useSideChat } from "./sideChat";
import { useUi } from "./ui";

function handleUiEvent(e: KvistcodeEvent) {
  switch (e.type) {
    case "terminal_output":
      routeTerminalOutput(e.terminalId, e.data);
      break;
    case "terminal_exit":
      routeTerminalExit(e.terminalId, e.code);
      break;
    case "navigate": {
      const ui = useUi.getState();
      if (e.to.view === "agent") ui.openAgent(e.to.agentId);
      // "inbox" is the wire name the tray and the voice assistant still send for the Needs you tab.
      else if (e.to.view === "inbox") ui.openMission("needs");
      else if (e.to.view === "mission_control") ui.setView("mission");
      else if (e.to.view === "new_agent") ui.openNewAgent();
      break;
    }
    case "attention": {
      const ui = useUi.getState();
      // Don't toast about an agent the user is already looking at (open, or tiled beside it).
      if (
        ui.view === "agents" &&
        ui.windowFocused &&
        e.reason !== "error" &&
        shownInAgentsView(useApp.getState().agents, e.agentId ?? undefined, ui)
      )
        return;
      const action = e.agentId ? { label: "Open", onClick: () => useUi.getState().openAgent(e.agentId) } : undefined;
      const id = e.requestId ? `perm-${e.requestId}` : `attn-${e.agentId}-${e.reason}`;
      const opts = { description: e.body, action, id };
      if (e.reason === "permission") toast.warning(e.title, opts);
      else if (e.reason === "error") toast.error(e.title, opts);
      // The turn ended but launched work is still running: a plain message, not a green "success".
      else if (e.body.startsWith(TURN_ONLY_PREFIX) || isResumedBody(e.body)) toast(e.title, opts);
      else toast.success(e.title, opts);
      break;
    }
    case "item_upserted":
      // Drop the approval toast once the request is answered (here or elsewhere).
      if ((e.item.kind === "permission" || e.item.kind === "question") && e.item.resolution !== null)
        toast.dismiss(`perm-${e.item.requestId}`);
      break;
    case "schedule_updated":
      publishScheduleEvent({ type: "updated", schedule: e.schedule });
      break;
    case "schedule_removed":
      publishScheduleEvent({ type: "removed", scheduleId: e.scheduleId });
      break;
    case "side_chat_updated":
      useSideChat.getState().upsert(e.entry);
      break;
    case "disk_low":
      if (e.tempDir) {
        toast.warning("Temp folder almost full", {
          id: "temp-disk-low",
          duration: 20_000,
          description: `${formatBytes(e.freeBytes)} left of ${formatBytes(e.totalBytes)} in ${e.tempDir}. Programs that write temp files there may start to fail.`,
        });
        break;
      }
      toast.warning("Disk almost full", {
        id: "disk-low",
        duration: 20_000,
        description: `${formatBytes(e.freeBytes)} left of ${formatBytes(e.totalBytes)}. Removing old build files can free space.`,
        action: { label: "Open Storage", onClick: () => useUi.getState().openSettings("storage") },
      });
      break;
    case "agent_removed": {
      const ui = useUi.getState();
      if (ui.selectedAgentId === e.agentId)
        useUi.setState({ selectedAgentId: tileNeighbour(useApp.getState().agents, ui.tileGroup, e.agentId) });
      if (ui.reviewAgentId === e.agentId) useUi.setState({ reviewAgentId: null });
      break;
    }
    default:
      break;
  }
}

/** failover === "ask": offer a one-click move when an agent hits its rate limit. */
function offerFailover(agent: Agent) {
  if (useApp.getState().settings?.failover !== "ask") return;
  const target = switchCandidates(agent)[0];
  toast.warning(`${agent.title} hit its rate limit`, {
    id: `limit-${agent.id}`,
    duration: 15_000,
    description: target ? `Move it to ${target.name} and keep going?` : "No other signed-in account for this provider.",
    action: target
      ? { label: `Switch to ${target.name}`, onClick: () => void switchAccount(agent, target, true) }
      : { label: "Open", onClick: () => useUi.getState().openAgent(agent.id) },
  });
}

/** How long events wait for the next frame in a visible window before being applied anyway. */
const VISIBLE_FALLBACK_MS = 120;
/** A hidden window has no frames and nobody watching: events are applied in coarse batches (and at once on return). */
const HIDDEN_FLUSH_MS = 1000;
/**
 * A resync that couldn't load the state (or an open conversation) tries again after this, doubling up to
 * RESYNC_RETRY_MAX_MS. So does a first start that failed.
 */
const RESYNC_RETRY_MS = 2000;
const RESYNC_RETRY_MAX_MS = 60_000;

/** Subscribe the stores to backend events. Returns an unsubscribe function. */
export function connectEvents(): () => void {
  let unlisten: (() => void) | null = null;
  let disposed = false;
  // Store-bound events are coalesced: everything that arrives within one animation frame
  // is applied in a single update (streaming can deliver hundreds of deltas per second).
  let queue: KvistcodeEvent[] = [];
  let raf = 0;
  let fallback: ReturnType<typeof setTimeout> | null = null;
  const flush = () => {
    if (raf) cancelAnimationFrame(raf);
    if (fallback) clearTimeout(fallback);
    raf = 0;
    fallback = null;
    const batch = queue;
    queue = [];
    if (batch.length === 0) return;
    const before = useApp.getState().agents;
    useApp.getState().applyEvents(batch);
    for (const e of batch) {
      handleUiEvent(e);
      if (e.type === "agent_updated" && e.agent.rateLimited && before[e.agent.id] && !before[e.agent.id].rateLimited) {
        offerFailover(e.agent);
      }
    }
  };
  const schedule = () => {
    if (raf) return;
    raf = requestAnimationFrame(flush);
    // rAF doesn't run while the window is hidden; don't let events pile up. Nobody is watching then, so the
    // batches are far apart: a hidden window with eight agents streaming costs one render a second, not eight.
    fallback = setTimeout(flush, document.hidden ? HIDDEN_FLUSH_MS : VISIBLE_FALLBACK_MS);
  };
  // A failed resync's next try, and whether it waits for the window to show (no polling while hidden).
  let retry: ReturnType<typeof setTimeout> | null = null;
  let retryWhenVisible = false;
  let failedTries = 0;
  /** Boots a resync has out: one that fails is that resync's to try again. */
  let resyncing = 0;
  /** Open conversations a resync couldn't reload: they show what they had before the drop until a load works. */
  const stale = new Set<string>();
  const tryAgain = () => {
    retryWhenVisible = false;
    // The state loaded but some conversations didn't: only those load again.
    if (useApp.getState().bootError) resync();
    else reload([...stale]);
  };
  const retryLater = () => {
    failedTries++;
    if (retry) clearTimeout(retry);
    retry = setTimeout(
      () => {
        retry = null;
        if (document.hidden) retryWhenVisible = true;
        else tryAgain();
      },
      Math.min(RESYNC_RETRY_MAX_MS, RESYNC_RETRY_MS * 2 ** Math.min(failedTries - 1, 5)),
    );
  };
  // Coming back: show everything that arrived meanwhile right away.
  const onVisible = () => {
    if (!document.hidden && queue.length > 0) flush();
    if (!document.hidden && retryWhenVisible) tryAgain();
  };
  document.addEventListener("visibilitychange", onVisible);

  /** Loads these open conversations again; one that fails keeps its old copy and is tried again. */
  const reload = (ids: string[]) => {
    const app = useApp.getState();
    const open = ids.filter((id) => app.agents[id] && app.items[id]);
    // Closed (dropped from memory) or deleted meanwhile: nothing to bring up to date.
    for (const id of ids) if (!open.includes(id)) stale.delete(id);
    void Promise.all(open.map((id) => useApp.getState().ensureItems(id, true))).then(() => {
      if (disposed) return;
      const now = useApp.getState();
      for (const id of open) {
        if (now.agents[id] && now.items[id] && now.itemsError[id]) stale.add(id);
        else stale.delete(id);
      }
      if (stale.size === 0) failedTries = 0;
      else if (!retry) retryLater();
    });
  };

  // Served by kvistcode-server, events can be missed (a lagging or reconnected stream): fetch the
  // state and the open timelines again. Never fires in the app or the mock.
  const resync = () => {
    if (disposed) return;
    if (retry) clearTimeout(retry);
    retry = null;
    retryWhenVisible = false;
    flush();
    const before = Object.keys(useApp.getState().agents);
    resyncing++;
    void useApp
      .getState()
      .boot()
      .then(() => {
        resyncing--;
        if (disposed) return;
        const app = useApp.getState();
        // Couldn't load the state: the page shows what it had before the drop until a load works. Try again.
        if (app.bootError) {
          retryLater();
          return;
        }
        // Agents deleted while the stream was down: move the selection off them, as agent_removed does.
        for (const id of before) if (!app.agents[id]) handleUiEvent({ type: "agent_removed", agentId: id });
        reload(Object.keys(app.items));
      });
  };
  const offResync = host !== "server" ? () => {} : onServerResync(resync);
  // State loaded before the stream first connected misses what happened in between: load it again.
  // Not while the first boot is still out (it answers about when the stream comes up): no second boot.
  // A first boot that failed is tried again now that the server answers.
  const offFirstConnect =
    host !== "server"
      ? () => {}
      : onServerFirstConnect(() => {
          const { booted, bootError } = useApp.getState();
          if (booted || bootError) resync();
        });
  // A first start that failed (the page says Kvistcode couldn't start) is tried again too, whichever
  // answered first, the stream or the state: that boot (App's, or its Try again) isn't a resync's.
  const offBootFailed =
    host !== "server"
      ? () => {}
      : useApp.subscribe((s) => {
          if (!s.booted && s.bootError && resyncing === 0 && !retry && !retryWhenVisible && !disposed) retryLater();
        });

  void onKvistcodeEvent((e) => {
    // Terminal output is latency-sensitive and doesn't touch the store.
    if (e.type === "terminal_output" || e.type === "terminal_exit") {
      handleUiEvent(e);
      return;
    }
    queue.push(e);
    schedule();
  })
    .then((fn) => {
      if (disposed) {
        fn();
        return;
      }
      unlisten = fn;
      // A cold start asked to open somewhere (`kvistcode --new-agent`): now nothing is missed.
      void api
        .takePendingNavigation()
        .then((to) => {
          if (to && !disposed) handleUiEvent({ type: "navigate", to });
        })
        .catch(() => {});
    })
    .catch((e: unknown) => {
      // Without the event stream the UI silently goes stale: say so, persistently.
      if (!disposed) useApp.setState({ connectionLost: errorMessage(e) });
    });
  return () => {
    disposed = true;
    document.removeEventListener("visibilitychange", onVisible);
    if (raf) cancelAnimationFrame(raf);
    if (fallback) clearTimeout(fallback);
    if (retry) clearTimeout(retry);
    offResync();
    offFirstConnect();
    offBootFailed();
    unlisten?.();
  };
}
