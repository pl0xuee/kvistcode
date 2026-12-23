import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const fakeDocument = { addEventListener: () => {}, removeEventListener: () => {}, visibilityState: "visible" };
vi.stubGlobal("document", fakeDocument);
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {} });
vi.stubGlobal("location", { hash: "", href: "http://phone.test/", search: "" });
vi.stubGlobal("history", { state: null, pushState: () => {}, replaceState: () => {}, back: () => {} });
afterAll(() => {
  vi.unstubAllGlobals();
});

const { discardPrompt, sendPrompt } = await import("./controller");
const { getState, setState } = await import("./store");
const { draftKey, purgeAllDrafts, purgeDraft, takeUnsent } = await import("./drafts");
const { loadDraft } = await import("@/components/Composer");

/** What a reload leaves: the stored text, none of the in-memory bubbles. */
const reload = () => setState({ pendingPrompts: {}, toasts: [] });

beforeEach(() => {
  localStorage.clear();
  reload();
});

describe("a message that failed to send", () => {
  it("comes back into the box after a reload, ahead of the typed draft", async () => {
    // No computer connected: the send fails.
    expect(await sendPrompt("a1", "first try")).toBe(false);
    expect(await sendPrompt("a1", "second try")).toBe(false);
    localStorage.setItem(draftKey("a1"), "half typed");
    reload();
    expect(loadDraft("a1")).toBe("first try\n\nsecond try\n\nhalf typed");
    // It moved into the draft, so it isn't restored twice.
    expect(localStorage.getItem(draftKey("a1"))).toBe("first try\n\nsecond try\n\nhalf typed");
    reload();
    expect(loadDraft("a1")).toBe("first try\n\nsecond try\n\nhalf typed");
  });

  it("is not copied into the box while its bubble (with Retry) is still on screen", async () => {
    await sendPrompt("a1", "still shown");
    expect(getState().pendingPrompts.a1?.[0]?.failed).toBe(true);
    expect(loadDraft("a1")).toBe("");
    reload();
    expect(loadDraft("a1")).toBe("still shown");
  });

  it("is forgotten once dismissed", async () => {
    await sendPrompt("a1", "never mind");
    discardPrompt("a1", getState().pendingPrompts.a1![0].id);
    reload();
    expect(loadDraft("a1")).toBe("");
  });

  it("is purged with the drafts (agent deleted, unpaired)", async () => {
    await sendPrompt("a1", "private a1");
    await sendPrompt("a2", "private a2");
    await sendPrompt("a3", "private a3");
    purgeDraft("a1");
    expect(takeUnsent("a1", new Set())).toEqual([]);
    purgeAllDrafts();
    expect(takeUnsent("a2", new Set())).toEqual([]);
    expect(takeUnsent("a3", new Set())).toEqual([]);
  });

  it("ignores a damaged store", () => {
    localStorage.setItem("kvistcode.unsent.a1", "{not json");
    expect(loadDraft("a1")).toBe("");
    localStorage.setItem("kvistcode.unsent.a1", JSON.stringify([{ key: 1 }, { key: "k", text: "ok" }]));
    expect(loadDraft("a1")).toBe("ok");
  });
});

describe("a message whose reply never came, after a reload", () => {
  const said = (seq: number, text: string) => ({ id: `u${seq}`, agentId: "a1", seq, ts: seq, kind: "user_message", text });
  const conversation = (...items: object[]) => setState({ timelines: { a1: { status: "ready", items } } as never });
  afterEach(() => setState({ timelines: {}, agents: {} }));
  /** Its reply never came (there is no computer here; promptInFlight.test.ts has one). */
  const cutOff = (text: string) => {
    void sendPrompt("a1", text);
    reload();
  };

  it("comes back into the box", () => {
    conversation(said(3, "earlier"));
    cutOff("on its way");
    expect(loadDraft("a1")).toBe("on its way");
  });

  it("does not when it got through: it is in the conversation or the queue", () => {
    conversation(said(3, "earlier"));
    cutOff("on its way");
    conversation(said(3, "earlier"), said(4, "on its way"));
    expect(loadDraft("a1")).toBe("");
    cutOff("queued one");
    setState({ agents: { a1: { id: "a1", queue: [{ id: "q1", text: "queued one" }] } } as never });
    expect(loadDraft("a1")).toBe("");
  });

  it("is not taken for the same words said earlier", () => {
    conversation(said(3, "continue"));
    cutOff("continue");
    expect(loadDraft("a1")).toBe("continue");
  });
});
