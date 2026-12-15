// Per-agent composer drafts (text only). Kept in memory for instant switching and
// persisted to localStorage (debounced) so they survive restarts. Bounded and pruned.
import type { Attachment } from "@/lib/types";
import type { BigPaste } from "@/lib/composerExtras";
import { mergeAttachments } from "@/lib/attachments";
import { restoreDraft } from "@/lib/draftRestore";
import { isSuppressed, useApp } from "@/store/app";

const KEY = "armada.drafts";
const MAX_DRAFTS = 50;
/** Most that is written to localStorage per draft (a pasted log shouldn't fill the quota). */
const MAX_CHARS = 20_000;
/** In memory a draft keeps everything (switching agents must never cut a big paste), up to this much. */
const MAX_MEMORY_CHARS = 2_000_000;

const drafts = new Map<string, string>(load());
/**
 * Drafts this tab changed (or cleared) since its last write. Tabs of the web app share the stored
 * copy: a write touches only these, so it can't bring back a draft another tab sent, or drop one
 * another tab typed.
 */
const changed = new Set<string>();
let timer: ReturnType<typeof setTimeout> | null = null;

function load(): [string, string][] {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const v: unknown = JSON.parse(raw);
    if (!v || typeof v !== "object") return [];
    return Object.entries(v as Record<string, unknown>).filter((e): e is [string, string] => typeof e[1] === "string");
  } catch {
    return [];
  }
}

function persist() {
  if (timer) clearTimeout(timer);
  timer = setTimeout(flushDrafts, 400);
}

/** Writes the drafts now. Also runs when the window is closing, so the last keystrokes survive a quit. */
export function flushDrafts() {
  if (timer) clearTimeout(timer);
  timer = null;
  // Drop drafts of agents that no longer exist (once agents are loaded). Before the first load works, the
  // list holds only agents that events brought in (the browser build's stream can be up while it fails).
  const { agents, booted } = useApp.getState();
  const loaded = booted && Object.keys(agents).length > 0;
  const gone = (id: string) => loaded && !agents[id] && !isSuppressed(id);
  for (const id of [...drafts.keys()]) if (gone(id)) drafts.delete(id);
  // Keep the most recently written drafts (Map preserves insertion order).
  trim(drafts);
  try {
    // Start from what is stored now (another tab may have written since) and apply only our changes.
    const stored = new Map(load());
    for (const id of changed) {
      stored.delete(id);
      const text = drafts.get(id);
      if (text) stored.set(id, text);
    }
    for (const id of [...stored.keys()]) if (gone(id)) stored.delete(id);
    trim(stored);
    const out: Record<string, string> = {};
    for (const [id, text] of stored) out[id] = text.slice(0, MAX_CHARS);
    localStorage.setItem(KEY, JSON.stringify(out));
    changed.clear();
  } catch {
    /* storage full or unavailable: in-memory drafts still work */
  }
}

function trim(map: Map<string, string>) {
  while (map.size > MAX_DRAFTS) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

/** Another tab wrote the drafts: take its copy of every draft this tab hasn't changed itself. */
export function syncDraftsFromStorage() {
  const stored = new Map(load());
  for (const id of [...drafts.keys()]) if (!changed.has(id) && !stored.has(id)) drafts.delete(id);
  for (const [id, text] of stored) {
    if (changed.has(id)) continue;
    // Our copy may be longer than what fits on disk: keep it while the stored part matches.
    const mine = drafts.get(id);
    if (mine !== undefined && mine.slice(0, MAX_CHARS) === text) continue;
    drafts.set(id, text);
  }
}

if (typeof window !== "undefined" && typeof document !== "undefined") {
  window.addEventListener("pagehide", flushDrafts);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flushDrafts();
  });
  // Other tabs of the web app share the stored drafts.
  window.addEventListener("storage", (e) => {
    if (e.key === KEY || e.key === null) syncDraftsFromStorage();
  });
}

export function getDraft(agentId: string): string {
  return drafts.get(agentId) ?? "";
}

export function setDraft(agentId: string, text: string) {
  changed.add(agentId);
  drafts.delete(agentId);
  if (text) drafts.set(agentId, text.slice(0, MAX_MEMORY_CHARS));
  persist();
}

// Inserting into the composer of a mounted agent view (e.g. terminal output): the composer
// owns its text state, so it subscribes and applies the insert itself.
type InsertListener = (text: string) => void;
const insertListeners = new Map<string, Set<InsertListener>>();

export function onDraftInsert(agentId: string, fn: InsertListener): () => void {
  let set = insertListeners.get(agentId);
  if (!set) insertListeners.set(agentId, (set = new Set()));
  set.add(fn);
  return () => {
    set.delete(fn);
    if (set.size === 0) insertListeners.delete(agentId);
  };
}

/** Appends `text` to the agent's draft (separated by a blank line) and focuses the composer. */
export function insertIntoDraft(agentId: string, text: string) {
  const subs = insertListeners.get(agentId);
  if (subs && subs.size > 0) {
    for (const fn of subs) fn(text);
    return;
  }
  const cur = getDraft(agentId);
  setDraft(agentId, cur.trim() ? `${cur.trimEnd()}\n\n${text}` : text);
}

// Pictures attached but not sent yet, per agent. Memory only (they are big), a few agents at most.
const MAX_PICTURE_DRAFTS = 12;
const pictures = new Map<string, Attachment[]>();

export function getDraftAttachments(agentId: string): Attachment[] {
  return pictures.get(agentId) ?? [];
}

export function setDraftAttachments(agentId: string, attachments: Attachment[]) {
  pictures.delete(agentId);
  if (attachments.length === 0) return;
  pictures.set(agentId, attachments);
  if (pictures.size > MAX_PICTURE_DRAFTS) pictures.delete(pictures.keys().next().value!);
}

// Big pastes (kept as chips, not in the box), per agent. Memory only, like pictures.
const pastes = new Map<string, BigPaste[]>();

export function getDraftPastes(agentId: string): BigPaste[] {
  return pastes.get(agentId) ?? [];
}

export function setDraftPastes(agentId: string, list: BigPaste[]) {
  pastes.delete(agentId);
  if (list.length === 0) return;
  pastes.set(agentId, list);
  if (pastes.size > MAX_PICTURE_DRAFTS) pastes.delete(pastes.keys().next().value!);
}

// Images sent in from elsewhere (e.g. Preview screenshots): the mounted composer owns its attachments
// and subscribes, like it does for text.
type AttachListener = (attachments: Attachment[]) => void;
const attachListeners = new Map<string, Set<AttachListener>>();

export function onAttachmentsInsert(agentId: string, fn: AttachListener): () => void {
  let set = attachListeners.get(agentId);
  if (!set) attachListeners.set(agentId, (set = new Set()));
  set.add(fn);
  return () => {
    set.delete(fn);
    if (set.size === 0) attachListeners.delete(agentId);
  };
}

/** Adds images to the agent's composer. False when no composer is showing (nothing was attached). */
export function insertAttachments(agentId: string, attachments: Attachment[]): boolean {
  const subs = attachListeners.get(agentId);
  if (!subs || subs.size === 0) return false;
  for (const fn of subs) fn(attachments);
  return true;
}

/** A message that couldn't be sent: its text, big pastes and pictures. */
export interface Unsent {
  text: string;
  pastes: BigPaste[];
  attachments: Attachment[];
}

// The composer showing an agent now takes back that agent's messages that failed to send. The one that sent
// it may be gone meanwhile (closed and opened again, a new composer), or show another agent now.
type UnsentListener = (unsent: Unsent) => void;
const unsentListeners = new Map<string, UnsentListener[]>();

export function onUnsentReturned(agentId: string, fn: UnsentListener): () => void {
  unsentListeners.set(agentId, [...(unsentListeners.get(agentId) ?? []), fn]);
  return () => {
    const rest = (unsentListeners.get(agentId) ?? []).filter((f) => f !== fn);
    if (rest.length) unsentListeners.set(agentId, rest);
    else unsentListeners.delete(agentId);
  };
}

/**
 * Puts a message that failed to send back into its agent's composer, in front of anything typed since:
 * the one showing the agent now, or its stored draft when none is.
 */
export function returnUnsent(agentId: string, unsent: Unsent) {
  const subs = unsentListeners.get(agentId);
  if (subs?.length) {
    subs[subs.length - 1](unsent);
    return;
  }
  setDraft(agentId, restoreDraft(getDraft(agentId), unsent.text));
  if (unsent.pastes.length) setDraftPastes(agentId, [...unsent.pastes, ...getDraftPastes(agentId)]);
  if (unsent.attachments.length) {
    setDraftAttachments(agentId, mergeAttachments(getDraftAttachments(agentId), unsent.attachments).next);
  }
}
