// A message that failed to send comes back into the composer showing its agent now, even when the one that
// sent it was closed (or moved to another agent) meanwhile; with none showing, into the stored draft.
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  getDraft,
  getDraftAttachments,
  getDraftPastes,
  onUnsentReturned,
  returnUnsent,
  setDraft,
  setDraftAttachments,
  setDraftPastes,
  type Unsent,
} from "./drafts";

const pic = (data: string) => ({ name: `${data}.png`, mimeType: "image/png", data });

afterEach(() => vi.unstubAllGlobals());

describe("a message that couldn't be sent", () => {
  it("goes into the stored draft when no composer shows its agent, in front of what was typed since", () => {
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {}, removeItem: () => {} });
    setDraft("u1", "typed meanwhile");
    setDraftPastes("u1", [{ id: 2, text: "later paste" }]);
    setDraftAttachments("u1", [pic("BBBB")]);
    returnUnsent("u1", {
      text: "fix the login bug",
      pastes: [{ id: 1, text: "big log" }],
      attachments: [pic("AAAA"), pic("BBBB")],
    });
    expect(getDraft("u1")).toBe("fix the login bug\n\ntyped meanwhile");
    expect(getDraftPastes("u1").map((p) => p.id)).toEqual([1, 2]);
    // The picture attached again since isn't doubled.
    expect(getDraftAttachments("u1").map((p) => p.data)).toEqual(["BBBB", "AAAA"]);
  });

  it("goes to the composer showing its agent now (the newest one), not to the stored draft", () => {
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {}, removeItem: () => {} });
    const old: Unsent[] = [];
    const now: Unsent[] = [];
    const offOld = onUnsentReturned("u2", (u) => old.push(u));
    const offNow = onUnsentReturned("u2", (u) => now.push(u));
    const other: Unsent[] = [];
    const offOther = onUnsentReturned("u3", (u) => other.push(u));
    returnUnsent("u2", { text: "hello", pastes: [], attachments: [] });
    expect(now.map((u) => u.text)).toEqual(["hello"]);
    expect(old).toEqual([]);
    expect(other).toEqual([]);
    expect(getDraft("u2")).toBe("");

    // That composer closes: the one still showing the agent takes the next one.
    offNow();
    returnUnsent("u2", { text: "again", pastes: [], attachments: [] });
    expect(old.map((u) => u.text)).toEqual(["again"]);

    // None left: the stored draft.
    offOld();
    offOld();
    returnUnsent("u2", { text: "stored", pastes: [], attachments: [] });
    expect(getDraft("u2")).toBe("stored");
    offOther();
  });
});
