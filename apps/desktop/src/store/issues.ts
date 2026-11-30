import { create } from "zustand";
import { api } from "@/lib/api";
import type { IssueList } from "@/lib/types";

/** How long an issue count is trusted before it is read from GitHub again (on mount or window focus, never polled). */
export const ISSUE_COUNT_TTL_MS = 5 * 60_000;

export interface IssueCount {
  /** Open issues fetched (at most the list limit). */
  count: number;
  /** GitHub has more than `count`. */
  truncated: boolean;
  at: number;
}

interface IssuesState {
  /** Open-issue counts by project path. */
  counts: Record<string, IssueCount>;
  /** Projects being read right now. */
  loading: Record<string, boolean>;
  /** Records a list read elsewhere (the Issues dialog), so the header count matches it. */
  noteList: (projectPath: string, list: IssueList) => void;
  /** Reads the open issues again unless a fresh count is known (`force` always reads). */
  refresh: (projectPath: string, force?: boolean) => Promise<void>;
}

const inFlight = new Map<string, Promise<void>>();

export const useIssues = create<IssuesState>((set, get) => ({
  counts: {},
  loading: {},
  noteList: (projectPath, list) =>
    set((s) => ({
      counts: {
        ...s.counts,
        [projectPath]: { count: list.issues.length, truncated: list.truncated, at: Date.now() },
      },
    })),
  refresh: (projectPath, force = false) => {
    const known = get().counts[projectPath];
    if (!force && known && Date.now() - known.at < ISSUE_COUNT_TTL_MS) return Promise.resolve();
    const running = inFlight.get(projectPath);
    if (running) return running;
    set((s) => ({ loading: { ...s.loading, [projectPath]: true } }));
    const p = api
      .githubIssues(projectPath)
      .then((list) => get().noteList(projectPath, list))
      // Not signed in, offline, issues turned off: the count just stays unknown (the dialog says why).
      .catch(() => {})
      .finally(() => {
        inFlight.delete(projectPath);
        set((s) => {
          const loading = { ...s.loading };
          delete loading[projectPath];
          return { loading };
        });
      });
    inFlight.set(projectPath, p);
    return p;
  },
}));

/** "12", or "100+" when GitHub has more than were read. */
export function issueCountLabel(c: IssueCount): string {
  return c.truncated ? `${c.count}+` : String(c.count);
}
