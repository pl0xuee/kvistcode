/** Unsent composer text per agent (localStorage, so it survives reloads). */
import { storage } from "./storage";

const PREFIX = "armada.draft.";
export const draftKey = (agentId: string) => `${PREFIX}${agentId}`;

/**
 * Bumped by every purge. A composer still open when one happens (the computer revoked this phone,
 * Unpair, the agent deleted) closes right after it: it must not write the text it held back.
 */
let purges = 0;
const agentPurges = new Map<string, number>();
/** Drafts kept only in memory (photos, answers being typed): `null` = every agent's. */
const memoryDrafts = new Set<(agentId: string | null) => void>();

/** Changes whenever `agentId`'s draft is purged (see `saveDraft`). */
export function draftGeneration(agentId: string) {
  return purges + (agentPurges.get(agentId) ?? 0);
}

/** Forget a draft held in memory along with the stored ones. */
export function onDraftsPurged(forget: (agentId: string | null) => void) {
  memoryDrafts.add(forget);
}

/** Store (or clear) a draft, unless it was purged after `since` (a `draftGeneration`) was taken. */
export function saveDraft(agentId: string, value: string, since: number) {
  if (draftGeneration(agentId) !== since) return;
  if (value.trim()) storage.set(draftKey(agentId), value);
  else storage.remove(draftKey(agentId));
}

/** Open message boxes, by agent: each takes text added from elsewhere (a line quoted in Review). */
const appenders = new Map<string, (text: string) => void>();

/** A message box is open for `agentId` (see appendToDraft); returns the cleanup. */
export function onDraftAppend(agentId: string, append: (text: string) => void): () => void {
  appenders.set(agentId, append);
  return () => {
    if (appenders.get(agentId) === append) appenders.delete(agentId);
  };
}

/** `a` then `b` on the same line ("fix a.ts:4 b.ts:9"), or `b` alone. */
export const joinDraft = (a: string, b: string) => (a.trim() ? `${a.trimEnd()} ${b}` : b);

/** Adds `text` to the agent's message: into its open message box, or into the saved draft for when it opens. */
export function appendToDraft(agentId: string, text: string) {
  const open = appenders.get(agentId);
  if (open) return open(text);
  storage.set(draftKey(agentId), joinDraft(storage.get(draftKey(agentId)) ?? "", text));
}

/** The agent was removed: its draft is useless now. */
export function purgeDraft(agentId: string) {
  agentPurges.set(agentId, (agentPurges.get(agentId) ?? 0) + 1);
  storage.remove(draftKey(agentId));
  storage.remove(unsentKey(agentId));
  for (const forget of memoryDrafts) forget(agentId);
}

/** Other per-pairing choices kept on this device: the last project, the remembered "together" groups and the folded projects (by folder path). */
const PAIRING_KEYS = ["armada.newAgent.last", "armada.together", "armada.fleet.collapsed", "kvistcode.web.foldedProjects"];

/** Unpairing: drafts, and the project and agent ids remembered for that desktop, may be private; don't leave them behind. */
export function purgeAllDrafts() {
  purges++;
  for (const forget of memoryDrafts) forget(null);
  for (const k of PAIRING_KEYS) storage.remove(k);
  try {
    for (let i = localStorage.length - 1; i >= 0; i--) {
      const k = localStorage.key(i);
      if (k?.startsWith(PREFIX) || k?.startsWith(UNSENT_PREFIX)) localStorage.removeItem(k);
    }
  } catch {
    // storage unavailable
  }
}

/**
 * Messages being sent or that failed to, per agent, by idempotency key. Their bubble lives in memory
 * only, so without this a reload lost the text; the next composer for the agent takes it back.
 */
const UNSENT_PREFIX = "kvistcode.unsent.";
const unsentKey = (agentId: string) => `${UNSENT_PREFIX}${agentId}`;
/** `afterSeq`: the last timeline seq when it was sent (see PendingPrompt); missing in older entries. */
type Unsent = { key: string; text: string; afterSeq?: number };

function readUnsent(agentId: string): Unsent[] {
  try {
    const list: unknown = JSON.parse(storage.get(unsentKey(agentId)) ?? "[]");
    return Array.isArray(list) ? list.filter((u): u is Unsent => typeof u?.key === "string" && typeof u?.text === "string") : [];
  } catch {
    return [];
  }
}

function writeUnsent(agentId: string, list: Unsent[]) {
  if (list.length) storage.set(unsentKey(agentId), JSON.stringify(list));
  else storage.remove(unsentKey(agentId));
}

export function rememberUnsent(agentId: string, key: string, text: string, afterSeq: number) {
  if (!text.trim()) return;
  writeUnsent(agentId, [...readUnsent(agentId).filter((u) => u.key !== key), { key, text, afterSeq }]);
}

export function forgetUnsent(agentId: string, key: string) {
  const list = readUnsent(agentId);
  if (list.some((u) => u.key === key)) writeUnsent(agentId, list.filter((u) => u.key !== key));
}

/** The messages this page no longer shows (it was reloaded), oldest first; they leave the store. */
export function takeUnsent(agentId: string, shown: ReadonlySet<string>): Unsent[] {
  const list = readUnsent(agentId);
  const back = list.filter((u) => !shown.has(u.key));
  if (back.length) writeUnsent(agentId, list.filter((u) => shown.has(u.key)));
  return back;
}
