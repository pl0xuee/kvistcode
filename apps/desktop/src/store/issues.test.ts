import { beforeEach, describe, expect, it, vi } from "vitest";
import type { IssueList } from "@/lib/types";

const calls: { path: string; resolve: (l: IssueList) => void; reject: (e: Error) => void }[] = [];
vi.mock("@/lib/api", () => ({
  api: {
    githubIssues: (path: string) => new Promise<IssueList>((resolve, reject) => calls.push({ path, resolve, reject })),
  },
}));

import { ISSUE_COUNT_TTL_MS, issueCountLabel, useIssues } from "./issues";

const list = (n: number, truncated = false): IssueList => ({
  issues: Array.from({ length: n }, (_, i) => ({
    number: i + 1,
    title: `Issue ${i + 1}`,
    url: "",
    author: null,
    labels: [],
    updatedAt: "",
  })),
  truncated,
});

describe("issue counts", () => {
  beforeEach(() => {
    calls.length = 0;
    useIssues.setState({ counts: {}, loading: {} });
    vi.useRealTimers();
  });

  it("asks GitHub once for a project however many headers want it", async () => {
    const a = useIssues.getState().refresh("/p");
    const b = useIssues.getState().refresh("/p");
    expect(calls).toHaveLength(1);
    expect(useIssues.getState().loading["/p"]).toBe(true);
    calls[0].resolve(list(3));
    await Promise.all([a, b]);
    expect(useIssues.getState().counts["/p"]).toMatchObject({ count: 3, truncated: false });
    expect(useIssues.getState().loading["/p"]).toBeUndefined();
  });

  it("trusts a fresh count, reads a stale one again, and always reads when forced", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000);
    useIssues.getState().noteList("/p", list(2));
    await useIssues.getState().refresh("/p");
    expect(calls).toHaveLength(0);

    const forced = useIssues.getState().refresh("/p", true);
    expect(calls).toHaveLength(1);
    calls[0].resolve(list(5));
    await forced;
    expect(useIssues.getState().counts["/p"].count).toBe(5);

    vi.setSystemTime(1_000_000 + ISSUE_COUNT_TTL_MS + 1);
    const stale = useIssues.getState().refresh("/p");
    expect(calls).toHaveLength(2);
    calls[1].resolve(list(5));
    await stale;
  });

  it("keeps the last count when GitHub can't be read", async () => {
    useIssues.getState().noteList("/p", list(4));
    const p = useIssues.getState().refresh("/p", true);
    calls[0].reject(new Error("offline"));
    await p;
    expect(useIssues.getState().counts["/p"].count).toBe(4);
    expect(useIssues.getState().loading["/p"]).toBeUndefined();
  });

  it("labels a cut-short list with a plus", () => {
    expect(issueCountLabel({ count: 7, truncated: false, at: 0 })).toBe("7");
    expect(issueCountLabel({ count: 100, truncated: true, at: 0 })).toBe("100+");
  });
});
