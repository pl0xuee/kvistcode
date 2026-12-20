import type { PermissionOption, TimelineItem } from "./types";

/** An approval of a plan (Claude's ExitPlanMode): the permission item carries the plan text. */
type PlanApprovalItem = Extract<TimelineItem, { kind: "permission" }> & { plan: string };

export function isPlanApproval(item: TimelineItem): item is PlanApprovalItem {
  return item.kind === "permission" && typeof item.plan === "string" && item.plan.length > 0;
}

export interface PlanChoice {
  option: PermissionOption;
  /** Short button label. */
  label: string;
  /** What the choice does, for the tooltip. */
  hint: string;
}

/** Wording per claude-agent-acp option id; anything it adds later falls back to its own name. */
const LABELS: Record<string, { label: string; hint: string }> = {
  "exit-plan-accept-edits": { label: "Approve · auto-accept edits", hint: "Run the plan and accept file edits without asking." },
  "exit-plan-default": { label: "Approve · review each edit", hint: "Run the plan; you approve every edit as it comes." },
  "exit-plan-auto": { label: "Approve · auto mode", hint: "Run the plan in auto mode." },
  "exit-plan-bypass": { label: "Approve · bypass permissions", hint: "Run the plan without any permission prompts." },
  "exit-plan-clear-accept-edits": { label: "Fresh context · auto-accept edits", hint: "Clear the conversation, then run the plan and accept edits." },
  "exit-plan-clear-auto": { label: "Fresh context · auto mode", hint: "Clear the conversation, then run the plan in auto mode." },
  "exit-plan-clear-bypass": { label: "Fresh context · bypass permissions", hint: "Clear the conversation, then run the plan without permission prompts." },
};

const isReject = (o: PermissionOption) => o.kind === "reject_once" || o.kind === "reject_always";

/**
 * The choices of a plan approval: the ways to approve, in the order the adapter offers them (the first is its
 * preferred one), and the one that sends the agent back to planning. `primary` is the choice the desktop shows
 * first and the one the A key picks: approve and review each edit (allow once), since no key may switch the
 * session's mode for you. Without such an option the first one leads, and no key picks it.
 */
export function planChoices(item: { options: PermissionOption[] }): {
  approve: PlanChoice[];
  primary: PlanChoice | undefined;
  keepPlanning: PermissionOption | undefined;
} {
  const approve = item.options
    .filter((o) => !isReject(o))
    .map((option) => {
      const known = LABELS[option.id];
      return { option, label: known?.label ?? option.name, hint: known?.hint ?? option.name };
    });
  const primary = approve.find((c) => c.option.kind === "allow_once") ?? approve[0];
  return { approve, primary, keepPlanning: item.options.find(isReject) };
}

/** The ways to approve with the primary one first (see planChoices). */
export function primaryFirst({ approve, primary }: { approve: PlanChoice[]; primary: PlanChoice | undefined }): PlanChoice[] {
  return primary ? [primary, ...approve.filter((c) => c !== primary)] : approve;
}

/** What a resolved plan approval says: which way it went, e.g. "Approved · auto-accept edits". */
export function planResolution(item: { options: PermissionOption[]; resolution: string | null }): {
  text: string;
  outcome: "approved" | "kept_planning" | "cancelled";
} {
  const chosen = item.options.find((o) => o.id === item.resolution);
  if (!chosen) return { text: "Cancelled", outcome: "cancelled" };
  if (isReject(chosen)) return { text: "Kept planning", outcome: "kept_planning" };
  const label = LABELS[chosen.id]?.label ?? chosen.name;
  return { text: label.startsWith("Approve") ? label.replace(/^Approve ·/, "Approved ·") : `Approved · ${label}`, outcome: "approved" };
}

/** The plan's first heading or line, for a compact summary. */
export function planTitle(plan: string): string {
  for (const raw of plan.split("\n")) {
    // Markdown marks go; an underscore inside a name (user_id) is part of the name.
    const line = raw
      .replace(/^#+\s*/, "")
      .replace(/[*`]/g, "")
      .replace(/(^|[^\p{L}\p{N}_])_+|_+(?![\p{L}\p{N}])/gu, "$1")
      .trim();
    if (line) return line.length > 90 ? `${line.slice(0, 89)}…` : line;
  }
  return "Plan";
}

/** The plan without its opening heading, for a card whose heading is already that title (planTitle). */
export function planBody(plan: string): string {
  const lines = plan.split("\n");
  const first = lines.findIndex((l) => l.trim() !== "");
  // A heading the title had to cut short stays in the body.
  if (first < 0 || !/^#+\s/.test(lines[first].trim()) || planTitle(plan).endsWith("…")) return plan;
  return lines
    .slice(first + 1)
    .join("\n")
    .replace(/^\s*\n/, "");
}
