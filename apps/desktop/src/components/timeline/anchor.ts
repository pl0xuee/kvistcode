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
 * running turn), and only one you just sent from this window (`sent`). A queued message that runs at the end
 * of a turn, a prompt from the phone or a scheduled one never moves the view under a reader.
 */
export function anchorsPrompt(it: TimelineItem | undefined, sent: boolean): boolean {
  return sent && !!it && startsTurn(it);
}

/** How long after you press send the prompt may still land and be anchored (the backend echoes it back). */
export const SENT_WINDOW_MS = 10_000;

export function sentRecently(sentAt: number | null, now: number): boolean {
  return sentAt !== null && now - sentAt >= 0 && now - sentAt < SENT_WINDOW_MS;
}

/**
 * Once the anchor lets go (the turn ended, or you scrolled), the spacer only ever shrinks to the part of it
 * still on screen: dropping room you are looking at would make the conversation jump. `visible` is how much
 * of the spacer is inside the viewport.
 */
export function trimmedPad(current: number, visible: number): number {
  return Math.min(current, Math.max(0, Math.ceil(visible)));
}

/** Sent on `window` when you send a prompt from this window: its conversation returns to the end. */
export const PROMPT_SENT_EVENT = "kvistcode:prompt-sent";

/** Tells `agentId`'s conversation that you sent it a prompt (the Composer calls this as it sends). */
export function announcePromptSent(agentId: string) {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(PROMPT_SENT_EVENT, { detail: agentId }));
}

/** The jump button's spoken label. */
export function jumpLabel(hasNew: boolean, queued: number): string {
  const parts = [hasNew ? "New activity, jump to latest" : "Jump to latest"];
  if (queued > 0) parts.push(`${queued} queued`);
  return parts.join(", ");
}
