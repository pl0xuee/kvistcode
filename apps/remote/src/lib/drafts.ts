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

/** The agent was removed: its draft is useless now. */
export function purgeDraft(agentId: string) {
  agentPurges.set(agentId, (agentPurges.get(agentId) ?? 0) + 1);
  storage.remove(draftKey(agentId));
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
      if (k?.startsWith(PREFIX)) localStorage.removeItem(k);
    }
  } catch {
    // storage unavailable
  }
}
