/** Whether an agent has made changes worth reviewing: what decides if the header offers Review. */
import type { TimelineItem } from "./types";

const EDITS = new Set(["edit", "delete", "move"]);

/** A pull request, a turn that ended with changed files, or a finished edit in the loaded conversation. */
export function hasChanges(items: readonly TimelineItem[] | undefined, hasPr: boolean): boolean {
  if (hasPr) return true;
  if (!items) return false;
  // From the end: the latest turns are where changes usually are, and the loop stops at the first.
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === "turn_summary" && it.files.length > 0) return true;
    if (it.kind === "tool_call" && it.status === "completed" && (EDITS.has(it.toolKind) || it.diffs.length > 0)) return true;
  }
  return false;
}
