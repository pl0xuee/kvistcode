import type { ToolKind, ToolStatus } from "./types";

/** Same as the desktop's `lib/toolTitle.ts`. The core's title for a tool call that hasn't said what it does. Never shown as is. */
export const TOOL_PLACEHOLDER = "Working…";

type ToolLike = { title: string; toolKind: ToolKind; status: ToolStatus; command: string | null };

const WORDS: Record<ToolKind, [running: string, done: string]> = {
  execute: ["Running a command", "Ran a command"],
  read: ["Reading a file", "Read a file"],
  edit: ["Editing a file", "Edited a file"],
  delete: ["Deleting a file", "Deleted a file"],
  move: ["Moving a file", "Moved a file"],
  search: ["Searching", "Searched"],
  fetch: ["Fetching a page", "Fetched a page"],
  think: ["Thinking", "Thought"],
  other: ["Using a tool", "Used a tool"],
};

/**
 * Whether a tool call's title says nothing: empty, the core's placeholder, or (for a shell call)
 * Claude Code's "Terminal" before the command is known.
 */
export function untitled(title: string, kind?: ToolKind): boolean {
  const t = title.trim();
  return t === "" || t === TOOL_PLACEHOLDER || t === "Working..." || (kind === "execute" && t === "Terminal");
}

/**
 * What a tool row says: its title, else its command (a shell call with no title is still that
 * command), else plain words for its kind ("Running a command"). Never a bare "Working…".
 */
export function toolTitle(c: ToolLike): string {
  if (!untitled(c.title, c.toolKind)) return c.title;
  const cmd = c.command?.trim().split("\n")[0];
  if (cmd) return cmd;
  const running = c.status === "pending" || c.status === "in_progress";
  return WORDS[c.toolKind]?.[running ? 0 : 1] ?? (running ? "Using a tool" : "Used a tool");
}

/** A running tool shows its time after this long. */
export const TOOL_ELAPSED_AFTER_MS = 30_000;
/** A running tool whose output hasn't changed for this long says so. */
export const TOOL_QUIET_AFTER_MS = 120_000;

const outputSeen = new Map<string, { len: number; at: number }>();

/**
 * When the output of tool call `id` last changed, as seen by this window: the first sighting counts
 * as a change (a reload can't know better). `len` is the output's current length.
 */
export function outputChangedAt(id: string, len: number, now: number): number {
  const seen = outputSeen.get(id);
  if (seen && seen.len === len) return seen.at;
  outputSeen.set(id, { len, at: now });
  if (outputSeen.size > 500) outputSeen.delete(outputSeen.keys().next().value as string);
  return now;
}

/** "2m 14s" once a running tool has gone `TOOL_ELAPSED_AFTER_MS`, and "no output for 3m" after a silence. */
export function toolClock(
  startedAt: number,
  outputAt: number,
  now: number,
  format: (ms: number) => string,
): { elapsed: string | null; quiet: string | null } {
  const ran = now - startedAt;
  const silent = now - Math.max(outputAt, startedAt);
  return {
    elapsed: ran >= TOOL_ELAPSED_AFTER_MS ? format(ran) : null,
    quiet: silent >= TOOL_QUIET_AFTER_MS ? `no output for ${Math.floor(silent / 60_000)}m` : null,
  };
}
