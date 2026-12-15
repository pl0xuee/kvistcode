// Events seen while `/api/state` is in flight. The snapshot may be older than them, so they
// are re-applied on top of it instead of being lost until the next refresh.

import type { Agent, ProjectLayout, RemoteAccount } from "./types";

export interface StateJournal {
  updated: Map<string, Agent>;
  removed: Set<string>;
  /** Account id -> the newest account, or null when it was removed. */
  accounts: Map<string, RemoteAccount | null>;
  /** The newest project layout from an event (undefined: none arrived). */
  projectLayout?: ProjectLayout;
}

export function newStateJournal(): StateJournal {
  return { updated: new Map(), removed: new Set(), accounts: new Map() };
}

function agentRecency(a: Agent) {
  return Math.max(a.updatedAt || 0, a.lastActivityAt || 0);
}

/** The snapshot's agents, accounts and layout with the journal's newer events applied (in place). */
export function applyStateJournal(
  j: StateJournal,
  snap: { agents: Record<string, Agent>; accounts: Record<string, RemoteAccount>; projectLayout: ProjectLayout },
): { agents: Record<string, Agent>; accounts: Record<string, RemoteAccount>; projectLayout: ProjectLayout } {
  const { agents, accounts } = snap;
  for (const [id, a] of j.updated) {
    const snapA = agents[id];
    if (!snapA || agentRecency(a) > agentRecency(snapA)) agents[id] = a;
  }
  for (const id of j.removed) delete agents[id];
  for (const [id, a] of j.accounts) {
    if (a) accounts[id] = a;
    else delete accounts[id];
  }
  return { agents, accounts, projectLayout: j.projectLayout ?? snap.projectLayout };
}
