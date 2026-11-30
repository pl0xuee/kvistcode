import { useMemo } from "react";
import { create } from "zustand";
import { triageQueue, type NeedsReason } from "@/lib/agents";
import type { Agent } from "@/lib/types";
import { useApp, usePendingPermissions, usePendingQuestions } from "@/store/app";

interface TriageStore {
  selectedId: string | null;
  select: (id: string | null) => void;
}

export const useTriageStore = create<TriageStore>((set) => ({
  selectedId: null,
  select: (selectedId) => set({ selectedId }),
}));

export interface TriageEntry {
  agent: Agent;
  reason: NeedsReason;
}

function computeQueue(agents: Record<string, Agent>): TriageEntry[] {
  return triageQueue(Object.values(agents));
}

/** Agents that need the user (acknowledged ones stay hidden until they do something new). */
export function useTriageQueue(): TriageEntry[] {
  const agents = useApp((s) => s.agents);
  return useMemo(() => computeQueue(agents), [agents]);
}

/** Non-hook snapshot of the queue (keyboard shortcuts). */
export function triageQueueNow(): TriageEntry[] {
  return computeQueue(useApp.getState().agents);
}

/** Advance the selection to the next queued agent (Ctrl/⌘+J while the view is open). */
export function selectNextTriage(queue: TriageEntry[]) {
  const { selectedId, select } = useTriageStore.getState();
  if (queue.length === 0) return;
  const i = queue.findIndex((e) => e.agent.id === selectedId);
  select(queue[(i + 1) % queue.length].agent.id);
}

export const REASON_LABEL: Record<NeedsReason, string> = {
  permission: "Needs you",
  budget: "Budget limit",
  rate_limited: "Rate limited",
  error: "Error",
  done: "Ready to review",
};

/** The pill text: a question is not an approval, so it reads "Needs you". */
export function reasonLabel(reason: NeedsReason, asksQuestion = false, backgroundRunning = false): string {
  if (reason === "done" && backgroundRunning) return "Turn finished, unread";
  return asksQuestion && reason === "permission" ? "Needs you" : REASON_LABEL[reason];
}

/** Agents whose blocker is a question (an approval request, if both, comes first). */
export function useQuestionAgents(): ReadonlySet<string> {
  const questions = usePendingQuestions();
  const permissions = usePendingPermissions();
  return useMemo(() => {
    const approving = new Set(permissions.map((p) => p.agent.id));
    return new Set(questions.filter((q) => !approving.has(q.agent.id)).map((q) => q.agent.id));
  }, [questions, permissions]);
}

// A word in the state's colour, no pill (the classes also clear the badge's border and padding). The amber
// reasons lead with the ringed "needs you" dot, so they differ from Working by shape too (see StatusDot).
export const REASON_TONE: Record<NeedsReason, string> = {
  permission: "border-transparent bg-transparent px-0 text-warn needs-mark",
  budget: "border-transparent bg-transparent px-0 text-warn needs-mark",
  rate_limited: "border-transparent bg-transparent px-0 text-warn needs-mark",
  error: "border-transparent bg-transparent px-0 text-err",
  done: "border-transparent bg-transparent px-0 text-ok",
};

/** Just the queue length (cheap subscription for badges and the window title). */
export function useTriageCount(): number {
  return useApp((s) => computeQueue(s.agents).length);
}
