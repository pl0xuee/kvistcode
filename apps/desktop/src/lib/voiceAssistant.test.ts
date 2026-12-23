import { describe, expect, it } from "vitest";
import {
  beginVa,
  endedText,
  endingLabel,
  formatCost,
  formatElapsed,
  initialVa,
  isLive,
  lastSession,
  logRows,
  mergeLog,
  modelName,
  reduceVa,
  MAX_LOG,
  PHASE_LABEL,
  type VaLogEntry,
  type VaRow,
} from "./voiceAssistant";

describe("reduceVa", () => {
  it("tracks state and clears levels when the session ends", () => {
    let s = beginVa();
    s = reduceVa(s, { type: "state", state: "listening", message: null });
    s = reduceVa(s, { type: "level", input: 0.4, output: 0 });
    expect(s.phase).toBe("listening");
    expect(isLive(s)).toBe(true);
    s = reduceVa(s, { type: "ended", reason: "ended", error: false });
    expect(s.phase).toBe("off");
    expect(s.inputLevel).toBe(0);
    expect(isLive(s)).toBe(false);
  });

  it("keeps an error visible with its message", () => {
    const s = reduceVa(beginVa(), { type: "ended", reason: "OpenAI rejected the API key.", error: true });
    expect(s.phase).toBe("error");
    expect(s.message).toMatch(/rejected/);
    expect(isLive(s)).toBe(false);
  });

  it("updates a caption in place and keeps a long conversation, up to a limit", () => {
    let s = beginVa();
    s = reduceVa(s, { type: "caption", role: "user", itemId: "a", text: "hel", done: false });
    s = reduceVa(s, { type: "caption", role: "user", itemId: "a", text: "hello", done: true });
    expect(s.log).toEqual([{ type: "caption", role: "user", itemId: "a", text: "hello", done: true }]);
    for (let i = 0; i < MAX_LOG + 9; i++)
      s = reduceVa(s, { type: "caption", role: "assistant", itemId: `i${i}`, text: "x", done: true });
    expect(s.log).toHaveLength(MAX_LOG);
    expect(s.log.at(-1)).toMatchObject({ itemId: `i${MAX_LOG + 8}` });
  });

  it("appends actions and ignores navigate", () => {
    let s = reduceVa(initialVa, {
      type: "action",
      id: "1",
      kind: "start_agent",
      summary: "Started",
      agentId: "a",
      ok: true,
    });
    expect(s.log).toHaveLength(1);
    s = reduceVa(s, { type: "navigate", view: "inbox", agentId: null });
    expect(s.log).toHaveLength(1);
  });

  it("pausing (mute, pause listening, go to sleep) keeps the session live but silent", () => {
    let s = reduceVa(beginVa(), { type: "state", state: "listening", message: null });
    s = reduceVa(s, { type: "level", input: 0.9, output: 0.1 });
    s = reduceVa(s, { type: "notice", message: "hiccup" });
    s = reduceVa(s, { type: "state", state: "paused", message: null });
    expect(s.phase).toBe("paused");
    expect(isLive(s)).toBe(true);
    expect(s.inputLevel).toBe(0);
    expect(s.outputLevel).toBe(0);
    expect(s.notice).toBeNull();
    // A late level event cannot make a paused panel look like it is hearing something.
    expect(reduceVa(s, { type: "level", input: 0.9, output: 0.4 }).inputLevel).toBe(0);
    expect(PHASE_LABEL.paused).toBe("Paused");
    // Unmuting reconnects, then listens again.
    s = reduceVa(s, { type: "state", state: "connecting", message: null });
    s = reduceVa(s, { type: "state", state: "listening", message: null });
    expect(reduceVa(s, { type: "level", input: 0.5, output: 0 }).inputLevel).toBe(0.5);
  });

  it("a paused session can still end", () => {
    const s = reduceVa({ ...beginVa(), phase: "paused" }, { type: "ended", reason: "ended", error: false });
    expect(s.phase).toBe("off");
  });
});

describe("formatting", () => {
  it("formats elapsed time", () => {
    expect(formatElapsed(0)).toBe("0:00");
    expect(formatElapsed(65)).toBe("1:05");
    expect(formatElapsed(600)).toBe("10:00");
  });
  it("formats cost", () => {
    expect(formatCost(0.001)).toBe("<$0.01");
    expect(formatCost(0.456)).toBe("$0.46");
    expect(formatCost(12.3)).toBe("$12.30");
  });
});

describe("the model a session runs on", () => {
  it("is kept for the session and forgotten by the next one", () => {
    const s = reduceVa(beginVa(), { type: "model", model: "gpt-live-1.2" });
    expect(s.model).toBe("gpt-live-1.2");
    expect(beginVa().model).toBeNull();
  });

  it("is shown as people write it", () => {
    expect(modelName("gpt-live-1.2")).toBe("GPT-Live 1.2");
    expect(modelName("gpt-realtime-2.1-mini")).toBe("GPT-Realtime 2.1 mini");
    expect(modelName("gpt-realtime")).toBe("GPT-Realtime");
    expect(modelName("my-model")).toBe("my-model");
  });
});

describe("the conversation", () => {
  const caption = (role: "user" | "assistant", itemId: string, text = itemId) =>
    ({ type: "caption", role, itemId, text, done: true }) as const;
  const action = (id: string, more = {}) =>
    ({
      type: "action",
      id,
      kind: "send_message",
      summary: "Sent",
      agentId: "a",
      ok: true,
      canUndo: true,
      ...more,
    }) as const;

  it("keeps what was said and done in the order it happened", () => {
    let s = beginVa();
    for (const e of [caption("user", "u1"), action("1"), caption("assistant", "a1"), caption("user", "u2")])
      s = reduceVa(s, e);
    expect(s.log.map((r) => (r.type === "caption" ? r.itemId : r.type))).toEqual(["u1", "action", "a1", "u2"]);
    // The same action again (undone, or its late result) changes in place.
    s = reduceVa(s, action("1", { canUndo: false, undone: true }));
    expect(s.log).toHaveLength(4);
    expect(s.log[1]).toMatchObject({ id: "1", undone: true });
  });

  it("starts below the one before it, and doesn't touch that one's captions", () => {
    const before: VaRow[] = [caption("user", "item1", "old")];
    let s = beginVa(before, 5);
    s = reduceVa(s, caption("user", "item1", "new"));
    expect(s.log.map((r) => (r.type === "caption" ? r.text : r.type))).toEqual(["old", "session", "new"]);
    expect(lastSession(s.log)).toHaveLength(1);
    expect(beginVa().log).toEqual([]);
  });

  const entries: VaLogEntry[] = [
    { id: "e1", at: 1, kind: "session", text: "" },
    { id: "e2", at: 2, kind: "user", text: "first" },
    { id: "e3", at: 3, kind: "session", text: "" },
    { id: "e4", at: 4, kind: "session", text: "" },
    { id: "e5", at: 5, kind: "user", text: "second" },
    { id: "e6", at: 6, kind: "action", text: "Sent", action: action("9") },
    { id: "e7", at: 7, kind: "session", text: "" },
  ];
  it("is read from the backend's log, without sessions in which nothing was said", () => {
    const show = (rows: VaRow[]) => rows.map((r) => (r.type === "caption" ? r.text : r.type));
    expect(show(logRows(entries, 1))).toEqual(["second", "action"]);
    expect(show(logRows(entries, 2))).toEqual(["first", "session", "second", "action"]);
    expect(logRows([], 2)).toEqual([]);
    // One that is running counts, whatever was said in it.
    expect(show(logRows(entries, 2, true))).toEqual(["second", "action", "session"]);
  });

  it("isn't doubled by what was heard while it was read", () => {
    const rows = logRows(entries, 1);
    const merged = mergeLog(rows, [
      caption("user", "e5", "second, and more"),
      action("9", { undone: true }),
      caption("assistant", "live2", "Done."),
    ]);
    expect(merged).toHaveLength(3);
    expect(merged[0]).toMatchObject({ text: "second, and more" });
    expect(merged[1]).toMatchObject({ id: "9", undone: true });
    expect(merged[2]).toMatchObject({ text: "Done." });
  });

  it("keeps the same words said twice", () => {
    const rows = logRows([{ id: "y1", at: 1, kind: "user", text: "Yes." }], 1);
    expect(mergeLog(rows, [caption("user", "y2", "Yes.")])).toHaveLength(2);
  });

  it("has one line where a session began while the log was read", () => {
    const show = (rows: VaRow[]) => rows.map((r) => (r.type === "caption" ? r.text : r.type));
    const began: VaRow[] = [{ type: "session", at: 9 }, caption("user", "new", "third")];
    expect(show(mergeLog(logRows(entries, 1), began))).toEqual(["second", "action", "session", "third"]);
    expect(show(mergeLog(logRows(entries, 2, true), began))).toEqual(["second", "action", "session", "third"]);
  });

  it("goes on in a new part when another session follows one that ended", () => {
    let s = reduceVa(beginVa(), { type: "state", state: "listening", message: null });
    s = reduceVa(s, caption("user", "a", "here"));
    s = reduceVa(s, { type: "ended", reason: "ended", error: false });
    expect(reduceVa(s, { type: "state", state: "error", message: "late" })).toBe(s);
    s = reduceVa(s, { type: "state", state: "connecting", message: null });
    s = reduceVa(s, caption("user", "b", "there"));
    expect(s).toMatchObject({ phase: "connecting", endedReason: null });
    expect(s.log.map((r) => (r.type === "caption" ? r.text : r.type))).toEqual(["here", "session", "there"]);
  });
});

describe("what a session is doing and when it ends", () => {
  const live = () => reduceVa(beginVa(), { type: "state", state: "thinking", message: null });

  it("shows the work until it is done, or the session pauses or ends", () => {
    const s = reduceVa(live(), { type: "working", label: "Checking your agents" });
    expect(s.working).toBe("Checking your agents");
    expect(reduceVa(s, { type: "working", label: null }).working).toBeNull();
    expect(reduceVa(s, { type: "state", state: "paused", message: null }).working).toBeNull();
    const ended = reduceVa(s, { type: "ended", reason: "ended", error: false });
    expect(ended.working).toBeNull();
    expect(reduceVa(ended, { type: "working", label: "late" }).working).toBeNull();
  });

  it("counts down to the maximum length, until it is extended", () => {
    let s = reduceVa(live(), { type: "usage", elapsedSecs: 540, costUsd: 0.5 });
    expect(endingLabel(s)).toBeNull();
    s = reduceVa(s, { type: "ending_soon", secs: 60 });
    expect(endingLabel(s)).toBe("Ending in 1 min");
    // Paused time isn't counted, and the warning comes only once.
    const paused = reduceVa(s, { type: "state", state: "paused", message: null });
    expect(endingLabel(paused)).toBeNull();
    expect(endingLabel(reduceVa(paused, { type: "state", state: "listening", message: null }))).toBe("Ending in 1 min");
    s = reduceVa(s, { type: "usage", elapsedSecs: 580, costUsd: 0.5 });
    expect(endingLabel(s)).toBe("Ending in 20 sec");
    s = reduceVa(s, { type: "usage", elapsedSecs: 610, costUsd: 0.5 });
    expect(endingLabel(s)).toBe("Ending now");
    expect(endingLabel(reduceVa(s, { type: "ending_soon", secs: null }))).toBeNull();
  });

  it("says why it ended", () => {
    expect(endedText("ended")).toBe("Session ended");
    expect(endedText("ended after silence")).toBe("Ended after silence");
    expect(endedText("the connection to the browser was lost")).toBe("The connection to this browser was lost");
  });
});
