// The rules the desktop app's alert engine follows (apps/desktop/src-tauri/src/attention.rs), for
// the browser to follow the same way when the desktop UI is served by kvistcode-server: quiet
// hours, smart mute, per-reason switches, titles that name the project, the soft "resumed" and
// "everything finished" alerts, the one-time re-ping of a waiting approval. Pure functions only;
// ./browser/attention.ts does the sounds and notifications.

import type { AttentionReason, NotificationSettings, QuietHours, SoundPack, SoundSettings } from "@/lib/types";

/** "22:00" → minutes since midnight; null unless exactly HH:MM. */
function minutes(hhmm: string): number | null {
  const m = /^(\d{2}):(\d{2})$/.exec(hhmm);
  if (!m) return null;
  const h = Number(m[1]);
  const min = Number(m[2]);
  return h < 24 && min < 60 ? h * 60 + min : null;
}

/** Whether quiet hours silence alerts at `now` (local time). Same start and end: all day; may wrap midnight. */
export function quietHoursActive(q: QuietHours, now: Date): boolean {
  if (!q.enabled) return false;
  const start = minutes(q.start);
  const end = minutes(q.end);
  if (start === null || end === null) return false;
  const t = now.getHours() * 60 + now.getMinutes();
  if (start === end) return true;
  return start < end ? t >= start && t < end : t >= start || t < end;
}

/** The project's folder name ("" when there is none). */
export function projectName(projectPath: string): string {
  const parts = projectPath.split(/[\\/]+/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : "";
}

/** "Fix tests · shop-app": the agent's title with its project, unless the title already names it. */
export function titleWithProject(title: string, project: string): string {
  const p = project.trim();
  if (!p || title.toLowerCase().includes(p.toLowerCase())) return title;
  return `${title} · ${p}`;
}

export function soundOn(s: SoundSettings, reason: AttentionReason): boolean {
  if (!s.enabled) return false;
  return reason === "permission" ? s.onPermission : reason === "done" ? s.onDone : s.onError;
}

/** Whether the notification switches let `reason` through. */
export function notifies(n: NotificationSettings, reason: AttentionReason): boolean {
  if (!n.enabled) return false;
  return reason === "permission" ? n.onPermission : reason === "done" ? n.onDone : n.onError;
}

/** "Resumed 3 agents after your rate limit reset": played quietly. */
export function isResumedBody(body: string): boolean {
  return body.startsWith("Resumed ") && body.endsWith(" after your rate limit reset");
}

/** How loud the quiet alerts are, as a share of the configured volume. */
export const SOFT = 0.45;

function oneLine(text: string): string {
  return text.split(/\s+/).filter(Boolean).join(" ");
}

function shorten(text: string, max: number): string {
  const chars = [...text];
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : text;
}

export function everythingFinishedBody(agents: number | null): string {
  if (agents && agents > 0) return `Everything finished. Its workflow (${agents} ${agents === 1 ? "agent" : "agents"}) is done.`;
  return "Everything finished. Its workflow is done.";
}

/** The "everything finished" alert's body: the interface's own summary, else the generic line and what the agent last said. */
export function finishedBody(agents: number | null, detail: string | null, said: string | null): string {
  const d = detail ? oneLine(detail) : "";
  if (d) return shorten(d, 240);
  const s = said ? oneLine(said) : "";
  if (!s) return everythingFinishedBody(agents);
  return shorten(`${everythingFinishedBody(agents)} Last message: “${shorten(s, 160)}”`, 240);
}

export function stillWaitingTitle(title: string): string {
  return `Still waiting: ${title}`;
}

export function stillWaitingBody(mins: number): string {
  return `Something has been waiting on you for over ${mins} minute${mins === 1 ? "" : "s"}.`;
}

/** Where a built-in sound is, relative to the page's base: `sounds/<pack>/<reason>.wav`. */
export function builtinSound(pack: SoundPack, reason: AttentionReason): string {
  return `sounds/${pack}/${reason}.wav`;
}

/** Drops a sound identical to one that started within 400 ms (two agents finishing at once). */
export class RepeatFilter {
  private last = new Map<string, number>();
  allow(key: string, now: number): boolean {
    const before = this.last.get(key);
    if (before !== undefined && now - before < 400) return false;
    this.last.set(key, now);
    return true;
  }
}

/**
 * Approvals waiting for an answer, for the one-time re-ping after `escalateAfterMins`. A new
 * request for the same agent restarts its clock; an answered one is forgotten.
 */
export class Escalations {
  private pending = new Map<string, { requestId: string | null; since: number; escalated: boolean }>();

  /** A permission alert arrived for `agentId`. */
  asked(agentId: string, requestId: string | null, now: number) {
    const p = this.pending.get(agentId);
    if (!p || (requestId !== null && p.requestId !== requestId)) {
      this.pending.set(agentId, { requestId, since: now, escalated: false });
    }
  }

  /** `requestId` was answered. */
  answered(agentId: string, requestId: string) {
    if (this.pending.get(agentId)?.requestId === requestId) this.pending.delete(agentId);
  }

  /**
   * Agents still waiting (`waiting`: ids of agents that need permission): forgets the rest,
   * starts the clock for ones not seen yet, and returns the ones due a re-ping.
   */
  due(waiting: Set<string>, mins: number, quiet: boolean, now: number): { agentId: string; requestId: string | null }[] {
    for (const id of [...this.pending.keys()]) if (!waiting.has(id)) this.pending.delete(id);
    for (const id of waiting) if (!this.pending.has(id)) this.pending.set(id, { requestId: null, since: now, escalated: false });
    if (mins <= 0 || quiet) return [];
    const out: { agentId: string; requestId: string | null }[] = [];
    for (const [agentId, p] of this.pending) {
      if (!p.escalated && now - p.since >= mins * 60_000) out.push({ agentId, requestId: p.requestId });
    }
    return out;
  }

  /** The re-ping went out (a suppressed one is tried again later). */
  escalated(agentId: string, requestId: string | null) {
    const p = this.pending.get(agentId);
    if (p && p.requestId === requestId) p.escalated = true;
  }

  get size(): number {
    return this.pending.size;
  }
}

/** The text in the favicon's badge: "" for none, "9+" past nine. */
export function badgeText(count: number): string {
  if (count <= 0) return "";
  return count > 9 ? "9+" : String(count);
}
