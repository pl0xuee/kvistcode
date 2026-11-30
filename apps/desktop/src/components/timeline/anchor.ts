import { startsTurn } from "@/lib/agents";
import type { TimelineItem } from "@/lib/types";

/**
 * A prompt you send moves near the top of the conversation and the reply grows under it, the way a chat
 * app does it, instead of the view chasing the end line by line. Room below the content (a spacer) lets
 * the prompt reach the top while the reply is still short; the spacer shrinks as the reply grows, and once
 * the reply fills the view the conversation follows the end as before. Because the spacer makes "the
 * bottom" exactly the anchored position, everything that pins to the bottom keeps working unchanged.
 */

/** Gap kept above an anchored prompt, in px. */
export const ANCHOR_GAP = 12;

/**
 * The spacer height that puts content offset `target` at the top of a `viewport`-tall scroller whose
 * content (without the spacer) is `content` tall. 0 once the content alone reaches that far.
 */
export function anchorPad(target: number, viewport: number, content: number): number {
  return Math.max(0, Math.ceil(target + viewport - content));
}

/**
 * Whether a newly added last row is a prompt to anchor: a message that starts a turn (not one sent into a
 * running turn), and only while the reader follows the conversation (never pull someone reading above).
 */
export function anchorsPrompt(it: TimelineItem | undefined, following: boolean): boolean {
  return following && !!it && startsTurn(it);
}

/** The jump button's spoken label. */
export function jumpLabel(hasNew: boolean, queued: number): string {
  const parts = [hasNew ? "New activity, jump to latest" : "Jump to latest"];
  if (queued > 0) parts.push(`${queued} queued`);
  return parts.join(", ");
}
