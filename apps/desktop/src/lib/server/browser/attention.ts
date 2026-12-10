// What the desktop app's shell does on alerts (src-tauri/src/attention.rs), done by the page when
// the desktop UI is served by kvistcode-server: a sound and a browser notification for every
// `attention` event, with the same quiet hours, smart mute and switches; the soft chime for a long
// task finished in front of you; the "everything finished" alert; one re-ping of an approval that
// waits too long. "Looking at it" means this tab is visible and focused, on that agent.

import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import type { AttentionReason, KvistcodeEvent } from "@/lib/types";
import {
  Escalations,
  finishedBody,
  isResumedBody,
  notifies,
  projectName,
  quietHoursActive,
  SOFT,
  soundOn,
  stillWaitingBody,
  stillWaitingTitle,
  titleWithProject,
} from "../alerts";
import { closeBrowserNotification, showBrowserNotification } from "../notifications";
import { browserCommand, onServerEvent, onServerReady } from "../transport";
import { playSound } from "./sounds";

let focusedAgent: string | null = null;
const escalations = new Escalations();
// Each agent's folder as the events bring it: the store applies events a frame (or, hidden, up to
// a second) later, so an agent that asks right after it starts isn't in the store yet.
const projectPaths = new Map<string, string>();

function pageFocused(): boolean {
  return typeof document !== "undefined" && !document.hidden && document.hasFocus();
}

function quiet(): boolean {
  const q = useApp.getState().settings?.quietHours;
  return !!q && quietHoursActive(q, new Date());
}

/** Plays and shows one alert; false when quiet hours or smart mute held it back. */
function alert(
  agentId: string,
  reason: AttentionReason,
  title: string,
  body: string,
  requestId: string | null,
  volume = 1,
): boolean {
  const settings = useApp.getState().settings;
  if (!settings || quiet()) return false;
  const focused = pageFocused();
  if (settings.notifications.smartMute && focused && focusedAgent === agentId) return false;
  if (soundOn(settings.sounds, reason)) void playSound(reason, volume).catch(() => {});
  if (notifies(settings.notifications, reason)) {
    const agent = useApp.getState().agents[agentId];
    showBrowserNotification({
      title: titleWithProject(title, projectName(agent?.projectPath ?? projectPaths.get(agentId) ?? "")),
      body,
      tag: `${agentId}:${reason}`,
      requestId,
      onClick: () => useUi.getState().openAgent(agentId),
    });
  }
  return true;
}

function onEvent(raw: unknown) {
  const e = raw as KvistcodeEvent;
  if (e.type === "agent_updated") projectPaths.set(e.agent.id, e.agent.projectPath);
  else if (e.type === "agent_removed") projectPaths.delete(e.agentId);
  if (e.type === "attention") {
    if (e.reason === "permission") escalations.asked(e.agentId, e.requestId, Date.now());
    const soft = e.reason === "done" && isResumedBody(e.body);
    alert(e.agentId, e.reason, e.title, e.body, e.requestId, soft ? SOFT : 1);
    syncEscalationTimer();
  } else if (e.type === "item_upserted" && e.item.kind === "permission" && e.item.resolution !== null) {
    escalations.answered(e.item.agentId, e.item.requestId);
    closeBrowserNotification(e.item.requestId);
  }
}

/** Every 30 s while an agent waits for an approval: re-ping once after `escalateAfterMins`. */
function escalationTick() {
  const { agents, settings } = useApp.getState();
  if (!settings) return;
  const waiting = new Set(
    Object.values(agents)
      .filter((a) => a.status === "needs_permission" && !a.archived)
      .map((a) => a.id),
  );
  const mins = settings.escalateAfterMins;
  for (const { agentId, requestId } of escalations.due(waiting, mins, quiet(), Date.now())) {
    const agent = agents[agentId];
    if (!agent) continue;
    if (alert(agentId, "permission", stillWaitingTitle(agent.title), stillWaitingBody(mins), requestId)) {
      escalations.escalated(agentId, requestId);
    }
  }
  syncEscalationTimer();
}

let timer: ReturnType<typeof setInterval> | null = null;

/** The timer runs only while something waits for an answer and re-pings are on. */
function syncEscalationTimer() {
  const { agents, settings } = useApp.getState();
  const want =
    (settings?.escalateAfterMins ?? 0) > 0 &&
    (escalations.size > 0 || Object.values(agents).some((a) => a.status === "needs_permission" && !a.archived));
  if (want && !timer) timer = setInterval(escalationTick, 30_000);
  else if (!want && timer) {
    clearInterval(timer);
    timer = null;
  }
}

let started = false;
onServerReady(() => {
  if (started) return;
  started = true;
  onServerEvent(onEvent);
  useApp.subscribe((s, prev) => {
    if (s.agents !== prev.agents || s.settings !== prev.settings) syncEscalationTimer();
  });
});

browserCommand("set_focus", (args) => {
  focusedAgent = typeof args.agentId === "string" ? args.agentId : null;
});

browserCommand("chime_watched", () => {
  const s = useApp.getState().settings;
  if (!s || !s.sounds.enabled || !s.sounds.chimeWhenWatching || quiet() || !pageFocused()) return;
  void playSound("done", SOFT).catch(() => {});
});

browserCommand("background_finished", (args) => {
  const agentId = String(args.agentId ?? "");
  const agent = useApp.getState().agents[agentId];
  if (!agent) return;
  const agents = typeof args.agents === "number" ? args.agents : null;
  const detail = typeof args.detail === "string" ? args.detail : null;
  alert(agentId, "done", agent.title, finishedBody(agents, detail, agent.lastMessage), null, SOFT);
});
