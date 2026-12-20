import type { AgentStatus } from "@/lib/types";

/**
 * Header widths (px) below which parts of the agent header make way for the title: the budget chip goes first,
 * then the account chip and every secondary button (they fold into the ⋯ menu).
 */
export const HEADER_NO_BUDGET_WIDTH = 600;
export const HEADER_TIGHT_WIDTH = 520;

export function headerFold(width: number): { noBudget: boolean; tight: boolean } {
  // Width 0 means not measured yet: show everything rather than flash a folded header.
  return { noBudget: width > 0 && width < HEADER_NO_BUDGET_WIDTH, tight: width > 0 && width < HEADER_TIGHT_WIDTH };
}

/** A tile header at least this wide (px) says its status in a word beside the dot, when the status needs you. */
export const TILE_STATUS_WORD_WIDTH = 340;

/**
 * The word a tile header puts beside its status dot, so a state never rests on colour alone: only the
 * states that want you. Working and idle tiles keep the plain dot.
 */
export function tileStatusWord(view: { dot: AgentStatus; limited: boolean }): string | null {
  if (view.limited) return "Rate limited";
  if (view.dot === "needs_permission") return "Needs you";
  if (view.dot === "error") return "Error";
  if (view.dot === "interrupted") return "Interrupted";
  return null;
}

/** Whether a full header says the status in words: not for a plain idle agent, and not on a usage limit (the limit chip says that). */
export function headerSaysStatus(view: { dot: AgentStatus; done: boolean; limited: boolean }): boolean {
  return !(view.dot === "idle" && !view.done) && !view.limited;
}
