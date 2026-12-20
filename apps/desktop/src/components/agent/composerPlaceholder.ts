import type { AgentStatus } from "@/lib/types";

/** What the message box knows when it picks its placeholder. */
export interface PlaceholderState {
  /** The agent's short name ("Claude"). */
  name: string;
  status: AgentStatus;
  /** What waits above the box: a question, a plan to approve, another approval, or nothing. */
  waiting: "question" | "plan" | "approval" | null;
  /** While busy, a message goes into the running turn (else it queues). */
  deliver: boolean;
  queued: number;
  /** The turn ended with background work still running. */
  background: boolean;
  justDone: boolean;
  commands: boolean;
  /** One short line, for the box of a tile that isn't focused. */
  brief?: boolean;
}

/** The message box's placeholder: what you can do now, said once (the docks and lines above say the rest). */
export function composerPlaceholder(s: PlaceholderState): string {
  if (s.status === "interrupted") return "Resume above, or send new instructions…";
  if (s.status === "stopped") return `Message ${s.name} to start it again…`;
  if (s.status === "needs_permission") {
    if (s.waiting === "plan") return "Approve the plan above, or type feedback…";
    if (s.brief) return s.waiting === "question" ? "Answer above, or type a message…" : "Allow or deny above…";
    if (s.waiting === "question")
      return s.deliver ? "Answer above, or type a message…" : "Answer above, or queue a message…";
    return s.deliver
      ? "Allow or deny above, or type a message…"
      : "Allow or deny above, or queue a message for after this turn…";
  }
  if (s.status === "working" || s.status === "starting") {
    if (s.brief) return s.deliver ? "Type a follow-up…" : "Queue a follow-up…";
    if (s.queued > 0)
      return `${s.name} is working. ${s.deliver ? "Type another message" : "Queue another message"}…  ↑ edits the last queued one`;
    return s.deliver
      ? `${s.name} is working. Type a follow-up: it reads it at its next step…`
      : `${s.name} is working. Queue a follow-up message…`;
  }
  if (s.background) return "Reply, or start something new…";
  if (s.justDone) return "Done. Reply, or start something new…";
  if (s.brief) return `Message ${s.name}…`;
  return s.commands ? `Message ${s.name}…  / for commands, @ for files` : `Message ${s.name}…  @ to mention files`;
}
