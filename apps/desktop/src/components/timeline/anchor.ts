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
 * Once the anchor lets go (you scrolled up), the room below the content is what is on screen of
 * it: it goes as you scroll it out of view, and it grows when the content above shrinks (a turn's steps
 * folding, the end line replacing the live one) so the view keeps its place instead of being clamped up.
 * `top` is where the view is meant to be (see `heldTop`).
 */
export function releasedPad(top: number, viewport: number, contentEnd: number): number {
  return Math.max(0, Math.ceil(top + viewport - contentEnd));
}

/**
 * Where the view is meant to be: the browser clamps scrollTop to the end when the content shrinks under a
 * view there, before we get to grow the room; then it is where it last was (`lastTop`), moved by as much as
 * what is on screen moved (`shift`: a row above the view that shrank moves it up, and the clamp was right).
 * A view moved up on purpose (a find, a jump) is not at the end, so it stays where it was put.
 */
export function heldTop(scrollTop: number, lastTop: number, maxTop: number, shift = 0): number {
  const meant = lastTop + shift;
  return scrollTop < meant && scrollTop >= maxTop - 1 ? meant : scrollTop;
}

/** Sent on `window` when you send a prompt from this window: its conversation returns to the end. */
export const PROMPT_SENT_EVENT = "kvistcode:prompt-sent";

/**
 * A send from this window. `startsTurn`: it goes to an agent that is not on a turn, so it starts one (a
 * message queued behind the running turn, or sent into it, does not); `failed`: the send didn't go through.
 */
export interface PromptSent {
  agentId: string;
  startsTurn: boolean;
  failed?: boolean;
}

/** Tells `agentId`'s conversation that you sent it a prompt (the Composer calls this as it sends). */
export function announcePromptSent(agentId: string, startsTurn: boolean, failed = false) {
  if (typeof window === "undefined") return;
  const detail: PromptSent = failed ? { agentId, startsTurn, failed } : { agentId, startsTurn };
  window.dispatchEvent(new CustomEvent(PROMPT_SENT_EVENT, { detail }));
}

/**
 * When the conversation last saw a send that may be anchored (see `anchorsPrompt`), after `sent`: only a
 * send that starts a turn counts, so a queued message that runs when the turn ends is never anchored; a
 * failed send is forgotten. `onTurn`: the conversation sees its agent on a turn (working, or asking for an
 * approval; a starting agent may have none yet, see `sendSurvives`).
 */
export function sentStamp(prev: number | null, sent: PromptSent, onTurn: boolean, now: number): number | null {
  if (sent.failed) return null;
  return sent.startsTurn && !onTurn ? now : prev;
}

/**
 * A send while the agent is starting is either the first message to an agent warming up (no turn yet: it
 * starts one) or one sent behind a prompt that is starting it (it queues). It stays a candidate for the
 * anchor only until something else lands: a running turn's reply always lands before a message queued
 * behind it. `starting`: the send was made while the agent was starting; `landed`: a row added at the end.
 */
export function sendSurvives(starting: boolean, landed: TimelineItem | undefined): boolean {
  return !starting || landed?.kind === "user_message";
}

/**
 * Whether a prompt that starts a turn came after the anchored one (`id`): a queued message, one from the
 * phone or a scheduled one took over, so the earlier prompt's place no longer matters.
 */
export function promptAfter(items: readonly TimelineItem[], id: string): boolean {
  for (let i = items.length - 1; i >= 0; i--) {
    if (items[i].id === id) return false;
    if (startsTurn(items[i])) return true;
  }
  return false;
}

/** How long after its turn ends the anchored prompt's layout is taken as settled (steps folded, end line shown). */
export const ANCHOR_SETTLE_MS = 1000;

/**
 * Whether the anchor can let go: its turn is over (`offTurnAt`, when the agent last went off a turn, after
 * the prompt was anchored at `anchoredAt`), the layout had time to settle, and the reply fills the view
 * (`pad` 0), so letting go moves nothing and the conversation stops measuring it on every change.
 */
export function anchorSettled(pad: number, offTurnAt: number | null, anchoredAt: number, now: number): boolean {
  return pad === 0 && offTurnAt !== null && offTurnAt >= anchoredAt && now - offTurnAt >= ANCHOR_SETTLE_MS;
}

/** The jump button's spoken label. */
export function jumpLabel(hasNew: boolean, queued: number): string {
  const parts = [hasNew ? "New activity, jump to latest" : "Jump to latest"];
  if (queued > 0) parts.push(`${queued} queued`);
  return parts.join(", ");
}
