import { toast } from "sonner";
import { create } from "zustand";
import { api, onVaEvent } from "@/lib/api";
import { capability } from "@/lib/capabilities";
import {
  beginVa,
  endedText,
  initialVa,
  isLive,
  lastSession,
  logRows,
  mergeLog,
  putAction,
  reduceVa,
  type VaEvent,
  type VaRow,
  type VaState,
} from "@/lib/voiceAssistant";
import { voiceCue } from "@/lib/voiceCues";
import { errorMessage } from "@/lib/utils";
import { useApp } from "./app";
import { shortcutOrder } from "./shortcutOrder";
import { tileIdsFor } from "@/lib/helpers";
import { emitVoiceBus, onVoiceBus, vaSessionHere, type VaRelayEvent } from "@/lib/voiceBus";
import { isServerHost } from "@/lib/host";
import { screenContextOf } from "@/lib/screenContext";
import { useUi, type MissionTab, type SettingsSection, type View } from "./ui";

interface VaStore extends VaState {
  /** Panel is showing (live session, or an error/summary that hasn't been dismissed). */
  visible: boolean;
  /** This window carries the session's microphone and sound (always in the desktop app). */
  here: boolean;
  /** The browser plays and records nothing until the page is clicked. */
  needsClick: boolean;
  dismiss: () => void;
}

export const useVa = create<VaStore>((set) => ({
  ...initialVa,
  visible: false,
  here: vaSessionHere(),
  needsClick: false,
  dismiss: () => set({ ...initialVa, visible: false, needsClick: false }),
}));

/** The live session is this window's. Kept until it has ended: the browser's part of it stops a moment before. */
let mine = false;
/** The session starts with a request and answers it, so nobody waits for the "go ahead" tone. */
let answersFirst = false;
/** Unmute once this window has taken a paused session over. */
let unmuteHere = false;
/** A start that hasn't come back yet; true once this window's session runs. */
let starting: Promise<boolean> | null = null;
/** Stopped while it was starting: end it as soon as it has begun. */
let stopWanted = false;
/** This window ended its session, or lost the server, before the server said so: what still comes from
 * that session, its "ended" last, is old news. */
let endOwed = false;
/** Muted here although the server couldn't be told: it won't report an unmute. */
let mutedAlone = false;
/** The kinds of event that came while the backend was asked for the session as it is now. */
let heardMeanwhile: Set<string> | null = null;
/** Cards answered or gone: an older answer from the backend must not bring them back. */
const closedCards = new Set<string>();

const cue = (kind: Parameters<typeof voiceCue>[0]) => {
  const s = useApp.getState().settings;
  if (s?.voiceAssistant.sounds) voiceCue(kind, s.sounds?.volume ?? 1);
};

/** Folds an event into the panel, with the tones that go with it. */
function apply(e: VaEvent): void {
  const before = useVa.getState();
  const own = mine || vaSessionHere();
  if (endOwed) {
    // A new session always begins with "connecting", after the old one's "ended".
    if (e.type === "ended" || (e.type === "state" && e.state === "connecting")) endOwed = false;
    if (e.type === "ended") return;
    if (endOwed && (e.type === "state" || isLive(before))) return;
  }
  heardMeanwhile?.add(e.type);
  if (e.type === "state") mutedAlone = false;
  if (e.type === "confirm_done") closedCards.add(e.id);
  if (e.type === "ended") {
    // Said already (the server's own end can come after this window noticed).
    if (!isLive(before) && before.endedReason !== null) return;
    const next = reduceVa(before, e);
    // The conversation stays readable; a session in which nothing was said just closes.
    const nothing = e.reason === "ended" && lastSession(next.log).length === 0;
    const visible = before.visible && (e.error || (own && !nothing));
    useVa.setState({ ...next, visible, here: vaSessionHere(), needsClick: false });
    if (!e.error && e.reason !== "ended" && own && !visible) toast.info(`Voice assistant: ${endedText(e.reason)}`);
    // A paused one was resting already.
    if (own && isLive(before) && (e.error || before.phase !== "paused")) cue(e.error ? "failed" : "rest");
    mine = false;
    answersFirst = false;
    mutedAlone = false;
    return;
  }
  useVa.setState((s) => reduceVa(s, e));
  if (e.type !== "state" || !own) return;
  if (e.state === "paused" && before.phase !== "paused") cue("rest");
  if (e.state === "listening" && before.phase === "connecting" && !answersFirst) cue("ready");
  if (e.state !== "connecting") answersFirst = false;
}

/** What the browser's half of a session reports (never in the desktop app). */
function onRelay(e: VaRelayEvent): void {
  switch (e.type) {
    case "here":
      if (e.here) mine = true;
      // It stops a moment before "ended" comes: until then the session still counts as this window's.
      useVa.setState((s) => (e.here || !isLive(s) ? { here: vaSessionHere() } : {}));
      return;
    case "attached": {
      endOwed = false;
      showLive(e.paused);
      void sync();
      resendScreen();
      if (e.paused && unmuteHere) setVaMuted(false);
      unmuteHere = false;
      return;
    }
    case "moved":
      mine = false;
      useVa.setState({ here: false, needsClick: false });
      return;
    case "none":
      unmuteHere = false;
      void checkEnded();
      return;
    case "closed":
      checkEndedSoon();
      return;
    case "resync":
      void sync();
      return;
    case "stopped":
      apply({ type: "ended", reason: "ended", error: false });
      endOwed = true;
      return;
    case "lost":
      apply({ type: "ended", reason: "The connection to Kvistcode's server was lost.", error: true });
      endOwed = true;
      return;
    case "needs_click":
      useVa.setState({ needsClick: e.on });
      return;
    case "woken":
      answersFirst = !!e.request;
      cue("heard");
  }
}

/** The panel shows a session: ask whether there still is one. */
async function checkEnded(): Promise<void> {
  if (starting || !isLive(useVa.getState())) return;
  try {
    if (await api.vaActive()) return;
  } catch {
    return; // can't tell
  }
  if (!starting && isLive(useVa.getState())) apply({ type: "ended", reason: "ended", error: false });
}

/** The "ended" event says why, if it still comes: give it a moment. */
const checkEndedSoon = () => void setTimeout(() => void checkEnded(), 1500);

/** Brings the panel up to date with the running session, quietly: no tones, and the window stays where it is. */
async function sync(): Promise<void> {
  const shown = new Set(useVa.getState().confirms.map((c) => c.id));
  const heard = new Set<string>();
  heardMeanwhile = heard;
  let events: VaEvent[];
  try {
    events = await api.vaSnapshot();
  } catch {
    // Not now: what the panel shows stays, and the next resync asks again.
    return loadLog();
  } finally {
    // A later request listens for itself.
    if (heardMeanwhile === heard) heardMeanwhile = null;
    else heard.add("late");
  }
  if (heard.has("late") || heard.has("ended")) return;
  if (!events.length) {
    endOwed = false;
    return checkEndedSoon();
  }
  // Its own events tell the rest.
  if (starting || endOwed) return;
  const cards = new Set(events.flatMap((e) => (e.type === "confirm_action" ? [e.id] : [])));
  useVa.setState((s) => {
    let next: VaState = s;
    // Neither is in the answer when there is nothing to tell.
    if (!heard.has("working")) next = { ...next, working: null };
    if (!heard.has("ending_soon")) next = { ...next, endsAtSecs: null };
    for (const e of events) {
      if (e.type === "confirm_action" ? !closedCards.has(e.id) : !heard.has(e.type)) next = reduceVa(next, e);
    }
    return { ...next, confirms: next.confirms.filter((c) => cards.has(c.id) || !shown.has(c.id)) };
  });
  await loadLog();
}

/** The last `sessions` sessions from the backend's log; nothing when it can't be read. */
async function earlier(sessions: number, running = false): Promise<VaRow[]> {
  try {
    return logRows(await api.vaLog(), sessions, running);
  } catch {
    return [];
  }
}

/** Shows the running session's conversation from its start, and the one before it. */
async function loadLog(): Promise<void> {
  const before = useVa.getState().log;
  const rows = await earlier(2, true);
  if (!rows.length || !isLive(useVa.getState())) return;
  useVa.setState((s) => ({
    log: mergeLog(
      rows,
      s.log.filter((r) => !before.includes(r)),
    ),
  }));
}

/** Screens the assistant can open by name (the tool's names match the window's). */
const SCREENS: ReadonlySet<string> = new Set(["usage", "schedules", "accounts", "settings", "compare"]);

const SETTINGS_SECTIONS: ReadonlySet<string> = new Set([
  "appearance", "sounds", "push", "notifications", "behavior", "budgets", "templates", "projects", "toolkit",
  "providers", "mcp", "tools", "agents", "remote", "voice", "assistant", "about", "keyboard", "models",
  "storage",
]); // prettier-ignore

export function applyNavigation(view: string, agentId: string | null, section: string | null = null) {
  const ui = useUi.getState();
  // The diff review is a sheet over everything: going anywhere else closes it, or it would hide where
  // the assistant just went.
  if (view !== "review" && ui.reviewAgentId) ui.setReviewAgent(null);
  if (view === "mission_control") {
    if (section === "needs" || section === "all" || section === "board") ui.openMission(section as MissionTab);
    else ui.setView("mission");
  } else if (view === "settings")
    ui.openSettings(section && SETTINGS_SECTIONS.has(section) ? (section as SettingsSection) : undefined);
  else if (view === "compare" && agentId) {
    // A comparison is shown by its group: the one the named agent belongs to.
    const groupId = useApp.getState().agents[agentId]?.groupId ?? null;
    if (groupId) ui.openCompare(groupId);
    else ui.setView("compare");
  } else if (SCREENS.has(view)) ui.setView(view as View);
  else if (view === "inbox")
    ui.openMission("needs"); // the tool's name for Needs you
  else if (view === "review" && agentId) {
    ui.openAgent(agentId);
    ui.setReviewAgent(agentId);
  } else if (agentId) ui.openAgent(agentId);
  else ui.setView("agents");
}

/** Subscribe the store to the backend's assistant events. Returns an unsubscribe function. */
export function connectVoiceAssistant(): () => void {
  let unlisten: (() => void) | null = null;
  let disposed = false;
  const stopReporting = reportScreen();
  const offRelay = onVoiceBus<VaRelayEvent>("va-relay", onRelay);
  void onVaEvent((e: VaEvent) => {
    // Another browser window's session moves that window, not this one.
    if (e.type === "navigate" && vaSessionHere()) applyNavigation(e.view, e.agentId, e.section ?? null);
    apply(e);
  }).then((un) => {
    if (disposed) return un();
    unlisten = un;
    // A session this page had before it was reloaded can carry on now.
    emitVoiceBus("va-window-ready");
  });
  return () => {
    disposed = true;
    unlisten?.();
    offRelay();
    stopReporting();
  };
}

/** Sends the current screen again, even if it was already sent (see `startVoiceAssistant`). */
let resendScreen: () => void = () => {};

/** Send the screen to the assistant again (the panel's Sync button). Does nothing without a live session. */
export function resyncScreen(): void {
  if (isLive(useVa.getState())) resendScreen();
}

/** While a session of this window is live, tell the backend what the window shows (screen, open agent,
 * highlighted text). Another browser window's screen must not become "this agent". */
function reportScreen(): () => void {
  let last = "";
  let timer: ReturnType<typeof setTimeout> | undefined;
  const push = () => {
    if (!isLive(useVa.getState()) || !vaSessionHere()) {
      last = "";
      return;
    }
    const agents = useApp.getState().agents;
    const order = shortcutOrder().map((a) => a.id);
    const ui = useUi.getState();
    // An agent that no longer exists isn't on screen (the pane shows the welcome page instead).
    const open = ui.selectedAgentId && agents[ui.selectedAgentId] ? ui.selectedAgentId : null;
    const shown = tileIdsFor(agents, open, ui.tileGroup, ui.tileHelpers);
    const ctx = screenContextOf({ ...ui, selectedAgentId: open }, window.getSelection()?.toString(), order, shown);
    const key = JSON.stringify(ctx);
    if (key === last) return;
    last = key;
    // A report that didn't arrive must be sent again, not skipped as "unchanged".
    api.vaSetScreen(ctx).catch(() => {
      if (last === key) last = "";
    });
  };
  // A drag-select fires many events: send once it settles. Nothing to do with no voice session
  // (going live sends the screen at once, below).
  const soon = () => {
    if (!isLive(useVa.getState())) return;
    clearTimeout(timer);
    timer = setTimeout(push, 250);
  };
  const offUi = useUi.subscribe(soon);
  // The sidebar's order moves as agents work. Check it at most once a second (a steady stream of updates
  // must not postpone it for ever), and send only when it changed.
  let agentsTimer: ReturnType<typeof setTimeout> | undefined;
  const offApp = useApp.subscribe((s, prev) => {
    const moved = s.agents !== prev.agents || s.settings?.projectLayout !== prev.settings?.projectLayout;
    if (!moved || agentsTimer !== undefined || !isLive(useVa.getState())) return;
    agentsTimer = setTimeout(() => {
      agentsTimer = undefined;
      push();
    }, 1000);
  });
  const offVa = useVa.subscribe((s, prev) => {
    if (isLive(s) !== isLive(prev)) push();
  });
  document.addEventListener("selectionchange", soon);
  resendScreen = () => {
    last = "";
    push();
  };
  push();
  return () => {
    resendScreen = () => {};
    clearTimeout(timer);
    clearTimeout(agentsTimer);
    offApp();
    offUi();
    offVa();
    document.removeEventListener("selectionchange", soon);
  };
}

/** The backend has a session the panel doesn't know about (e.g. after an error state): show it again. */
function showLive(paused = false) {
  useVa.setState((s) => ({
    ...s,
    phase: isLive(s) ? s.phase : paused ? "paused" : "listening",
    message: null,
    endedReason: null,
    visible: true,
  }));
}

/** Talk in this window instead of the one that has the session: its microphone and sound move here. */
export function talkHere(): void {
  unmuteHere = true;
  emitVoiceBus("va-attach");
}

async function backendActive(): Promise<boolean> {
  try {
    return await api.vaActive();
  } catch {
    return false;
  }
}

/** `request`: what the user asked right after the wake phrase; the assistant answers it first.
 * True: a session runs in this window. Asked again while it starts, it is the same start. */
export function startVoiceAssistant(request?: string | null): Promise<boolean> {
  if (starting) return starting;
  if (!useApp.getState().settings?.voiceAssistant.enabled) {
    useUi.getState().openSettings("assistant");
    return Promise.resolve(false);
  }
  if (isLive(useVa.getState())) return Promise.resolve(true);
  stopWanted = false;
  const run = begin(request).finally(() => {
    starting = null;
  });
  starting = run;
  return run;
}

async function begin(request?: string | null): Promise<boolean> {
  // The backend is the source of truth: a session can outlive what the panel believes.
  let active = await backendActive();
  // One that was ended here a moment ago is about to be gone: don't go back to it.
  for (let i = 0; active && endOwed && i < 10; i++) {
    await new Promise((r) => setTimeout(r, 200));
    active = await backendActive();
  }
  if (stopWanted) return false;
  if (active) {
    if (!vaSessionHere()) {
      talkHere();
      return false;
    }
    showLive();
    // Not while this start is still going on (see `sync`).
    setTimeout(() => void sync());
    return true;
  }
  const before = useVa.getState();
  // The conversation before this one stays above it.
  const kept = lastSession(before.log);
  closedCards.clear();
  // This window's from the first moment: "Talk here" would only get in the way of the start.
  mine = true;
  useVa.setState({ ...beginVa(kept), visible: true, here: true, needsClick: false });
  answersFirst = !!request;
  if (!kept.length)
    void earlier(1).then((rows) => {
      if (rows.length) useVa.setState((s) => (isLive(s) ? { log: [...beginVa(rows).log, ...s.log] } : {}));
    });
  try {
    await api.vaStart(request);
  } catch (e) {
    answersFirst = false;
    if (await backendActive()) {
      mine = vaSessionHere();
      showLive();
      useVa.setState({ here: mine });
      setTimeout(() => void sync());
      return false;
    }
    mine = false;
    const error = errorMessage(e);
    const idle = { ...initialVa, here: vaSessionHere(), needsClick: false };
    // An open panel says it itself, below the conversation it had.
    if (before.visible)
      useVa.setState({ ...idle, log: before.log, phase: "error", message: error, endedReason: error });
    else {
      useVa.setState({ ...idle, visible: false });
      toast.error("Couldn't start the voice assistant", { description: error });
    }
    cue("failed");
    return false;
  }
  if (stopWanted) {
    await endSession();
    return false;
  }
  // The panel went live (and sent the screen) before the session existed, and starting a session
  // clears what the backend knew: send it again so the assistant sees the open agent right away.
  resendScreen();
  return isLive(useVa.getState());
}

/**
 * The wake phrase was heard while no session was running. A paused session is woken by the core
 * itself, so a live one (or one the core still has) is left alone.
 */
export async function wakeVoiceAssistant(request: string | null): Promise<void> {
  // The session of this window takes the microphone that heard it.
  const ours = () => !!starting || (isLive(useVa.getState()) && vaSessionHere());
  if (ours()) return;
  if (useApp.getState().settings?.voiceAssistant.enabled && !isLive(useVa.getState())) {
    cue("heard");
    if (!(await backendActive())) {
      await startVoiceAssistant(request);
      return;
    }
  }
  // Nothing starts here (another window was first, say): that microphone is let go.
  if (!ours()) emitVoiceBus("va-wake-unused");
}

/** Something typed: part of the running conversation, or the start of one. False: it wasn't taken. */
export async function sayToVoiceAssistant(text: string): Promise<boolean> {
  const words = text.trim();
  if (!words) return false;
  if (starting && !(await starting)) return false;
  if (isLive(useVa.getState()) || (await backendActive())) {
    try {
      if (await api.vaSay(words)) return true;
    } catch (e) {
      toast.error("Couldn't send that to the voice assistant", { description: errorMessage(e) });
      return false;
    }
    // The session the panel shows is gone: say so, and leave the words with the user.
    if (isLive(useVa.getState())) {
      void checkEnded();
      return false;
    }
  }
  // Somebody else's start would not say these words.
  if (starting) return false;
  return startVoiceAssistant(words);
}

/** Go on past the maximum length. The backend's event takes the warning away. */
export function extendVoiceAssistant(): void {
  void api.vaExtend().catch((e) => toast.error("Couldn't keep the session going", { description: errorMessage(e) }));
}

/** Take an action back; its row then says so. */
export async function undoVaAction(id: string): Promise<void> {
  try {
    const action = await api.vaUndo(id);
    useVa.setState((s) => ({ log: putAction(s.log, action) }));
  } catch (e) {
    toast.error("Couldn't undo that", { description: errorMessage(e) });
  }
}

export async function stopVoiceAssistant(): Promise<void> {
  if (starting) stopWanted = true;
  else await endSession();
}

async function endSession(): Promise<void> {
  try {
    await api.vaStop();
  } catch {
    /* already gone */
  }
}

/** Title-bar / composer / shortcut toggle: unmutes a paused session, stops one that is
 * active, starts one otherwise. One in another browser window moves here. */
export function toggleVoiceAssistant(): void {
  const voice = capability("voice");
  if (!voice.available) {
    toast.info(voice.reason);
    return;
  }
  if (starting) {
    stopWanted = true;
    return;
  }
  if (isLive(useVa.getState()) && !vaSessionHere()) return talkHere();
  if (useVa.getState().phase === "paused") {
    setVaMuted(false);
    return;
  }
  void (async () => {
    if (isLive(useVa.getState()) || (vaSessionHere() && (await backendActive()))) await stopVoiceAssistant();
    else await startVoiceAssistant();
  })();
}

/** Esc: end the session if one is active (even if the panel thinks it is over), else dismiss the panel. */
export async function escapeVoiceAssistant(): Promise<void> {
  if (starting) return stopVoiceAssistant();
  const live = isLive(useVa.getState());
  // Another window's session goes on; only this panel closes.
  if (live && !vaSessionHere()) useVa.setState({ visible: false });
  else if (live || (vaSessionHere() && (await backendActive()))) await stopVoiceAssistant();
  else useVa.getState().dismiss();
}

/** Answer a confirmation card. The card goes away at once so it can't be answered twice. */
export function answerVaConfirm(id: string, accept: boolean): void {
  closedCards.add(id);
  useVa.setState((s) => ({ confirms: s.confirms.filter((c) => c.id !== id) }));
  // It didn't arrive: the card is still open there, and comes back with the next resync.
  void api.vaConfirm(id, accept).catch(() => closedCards.delete(id));
}

/** Mute (pause listening) or unmute. The backend closes the microphone and the connection
 * and reports the new state with a `va-event`, so the panel only changes when that is true. */
export function setVaMuted(muted: boolean): void {
  api.vaSetMuted(muted).then(
    () => {
      // The backend never knew it was muted, so it has nothing to report.
      if (!muted && mutedAlone) void sync();
    },
    (e) => {
      if (!isLive(useVa.getState())) return;
      // A browser closes its microphone itself, whatever the server says.
      if (muted && isServerHost() && vaSessionHere()) {
        apply({ type: "state", state: "paused", message: null });
        mutedAlone = true;
        toast.warning("Muted in this window only", {
          description: "Kvistcode's server can't be reached. It is told as soon as it answers again.",
        });
      } else
        toast.error(muted ? "Couldn't mute the voice assistant" : "Couldn't unmute the voice assistant", {
          description: errorMessage(e),
        });
    },
  );
}
