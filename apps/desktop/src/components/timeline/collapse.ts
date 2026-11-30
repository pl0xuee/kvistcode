/**
 * Progressive disclosure for agent output. Messages never fold: what the agent says stays in full, so
 * nothing moves under the reader. Only long code blocks open folded, and once a block has shown in full
 * (it streamed in view, or the reader opened it) it stays open, even when its row is virtualized out
 * and back in.
 */

/** Bubbles up to the conversation: stop following the stream (something grew below the reader). */
export const UNFOLLOW_EVENT = "kvistcode:timeline-unfollow";

export type MessageRole =
  /** The closing message of the latest turn: what the reader came for. */
  | "latest"
  /** The closing message of an earlier turn. */
  | "answer"
  /** A working note between tool calls. */
  | "narration";

/**
 * How a message is typeset: the closing message of a turn is the answer; everything else is a working
 * note. While the latest turn still runs, its newest message is the answer in the making until the agent
 * moves on to a tool call (`trailingActivity`): then it was narration all along.
 */
export function messageRole(m: {
  /** Closes its turn. */
  final: boolean;
  /** Closes the latest turn that has an answer. */
  latest: boolean;
  /** Tool calls, thoughts or approvals follow it in its turn. */
  trailingActivity: boolean;
  /** The agent is mid-turn (working, starting or waiting for approval). */
  turnOpen: boolean;
}): MessageRole {
  if (!m.final) return "narration";
  if (!m.latest) return "answer";
  return m.turnOpen && m.trailingActivity ? "narration" : "latest";
}

/** Code blocks: longer than this many lines they open folded to `CODE_PREVIEW_LINES`. */
export const CODE_COLLAPSE_LINES = 30;
export const CODE_PREVIEW_LINES = 14;

export function codeCollapses(lineCount: number, watched: boolean): boolean {
  return !watched && lineCount > CODE_COLLAPSE_LINES;
}

/** Code blocks shown in full so far, by their text: module-level, so it outlives a virtualized row. */
const codeShown = new Set<string>();
const CODE_SHOWN_MAX = 500;

export function codeWasShown(code: string): boolean {
  return codeShown.has(code);
}

export function markCodeShown(code: string, shown: boolean) {
  if (!shown) {
    codeShown.delete(code);
    return;
  }
  if (codeShown.has(code)) return;
  // Oldest first: a long session must not keep every block it ever streamed.
  if (codeShown.size >= CODE_SHOWN_MAX) codeShown.delete(codeShown.values().next().value as string);
  codeShown.add(code);
}

/** Hiding less than this many lines isn't worth a control: the message just shows in full. */
const SLACK_LINES = 2;

/** A message you wrote folds behind "Show all" past this many (wrapped) lines: a pasted log would fill the conversation. */
export const USER_FOLD_LINES = 24;
const USER_LINE_CHARS = 80;

/** Wrapped lines of a message, roughly (a bubble is about 80 characters wide). */
export function userMessageLines(text: string): number {
  let n = 0;
  for (const line of text.split("\n")) n += Math.max(1, Math.ceil(line.length / USER_LINE_CHARS));
  return n;
}

export function userMessageFolds(text: string): boolean {
  return userMessageLines(text) > USER_FOLD_LINES + SLACK_LINES;
}
