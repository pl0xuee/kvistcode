/**
 * Folding a long answer by hand. Nothing folds by itself: a finished message taller than
 * `ANSWER_FOLD_LINES` lines offers "Fold this answer" in its hover actions, and only that folds it, to
 * its first `ANSWER_PREVIEW_LINES` lines and a "Show more" button. Which messages are folded is kept
 * here, module-level, so a fold outlives its row being virtualized out and back in.
 */

/** A message taller than this many lines (plus a little slack) can be folded. */
export const ANSWER_FOLD_LINES = 18;
/** A folded message shows this many lines. */
export const ANSWER_PREVIEW_LINES = 8;
/** Folding away fewer lines than this isn't worth it. */
const SLACK_LINES = 2;

export function answerCanFold(heightPx: number, linePx: number): boolean {
  return linePx > 0 && heightPx > (ANSWER_FOLD_LINES + SLACK_LINES) * linePx;
}

/** How tall a folded message is. */
export function foldedHeightPx(linePx: number): number {
  return ANSWER_PREVIEW_LINES * linePx;
}

/** About how many lines a fold hides (for "Show more · N more lines"). */
export function foldedAwayLines(heightPx: number, linePx: number): number {
  if (linePx <= 0) return 0;
  return Math.max(0, Math.round((heightPx - foldedHeightPx(linePx)) / linePx));
}

const folded = new Set<string>();
const FOLDED_MAX = 500;

export function isAnswerFolded(id: string): boolean {
  return folded.has(id);
}

export function setAnswerFolded(id: string, fold: boolean) {
  if (!fold) {
    folded.delete(id);
    return;
  }
  if (folded.has(id)) return;
  // Oldest first: a long session must not keep every fold forever.
  if (folded.size >= FOLDED_MAX) folded.delete(folded.values().next().value as string);
  folded.add(id);
}
