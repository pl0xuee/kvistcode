// The panel through a session's life: what stays when it ends, typing, undo, another window, tones.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emitVoiceBus, onVoiceBus, setVaRelaying, type VaRelayEvent } from "@/lib/voiceBus";
import type { VaAction, VaEvent, VaLogEntry } from "@/lib/voiceAssistant";
import { useApp } from "./app";
import {
  connectVoiceAssistant,
  answerVaConfirm,
  escapeVoiceAssistant,
  extendVoiceAssistant,
  sayToVoiceAssistant,
  setVaMuted,
  startVoiceAssistant,
  toggleVoiceAssistant,
  undoVaAction,
  useVa,
  wakeVoiceAssistant,
} from "./voiceAssistant";

const h = vi.hoisted(() => ({
  server: true,
  active: false,
  calls: [] as unknown[][],
  log: [] as unknown[],
  snapshot: [] as unknown[],
  /** Holds the answers of `vaStart` and `vaSnapshot` back until it resolves. */
  gate: null as Promise<void> | null,
  startError: null as string | null,
  muteError: null as string | null,
  confirmError: null as string | null,
  sayTaken: true,
  undoError: null as string | null,
  toasts: [] as string[],
  cues: [] as string[],
}));
vi.mock("@/lib/host", async (original) => ({
  ...(await original<typeof import("@/lib/host")>()),
  isServerHost: () => h.server,
}));
vi.mock("sonner", () => {
  const add = (text: string) => void h.toasts.push(text);
  return { toast: Object.assign(add, { info: add, error: add, warning: add }) };
});
vi.mock("@/lib/voiceCues", () => ({ voiceCue: (kind: string) => void h.cues.push(kind) }));
vi.mock("@/lib/api", () => ({
  api: {
    vaActive: async () => h.active,
    vaStart: async (request?: string | null) => {
      h.calls.push(["start", request ?? null]);
      await h.gate;
      if (h.startError) throw h.startError;
      h.active = true;
      setVaRelaying(true);
    },
    vaStop: async () => void h.calls.push(["stop"]),
    vaSay: async (text: string) => {
      h.calls.push(["say", text]);
      return h.sayTaken;
    },
    vaExtend: async () => void h.calls.push(["extend"]),
    vaUndo: async (id: string) => {
      h.calls.push(["undo", id]);
      if (h.undoError) throw h.undoError;
      return { ...sent, canUndo: false, undone: true };
    },
    vaLog: async () => h.log,
    vaSnapshot: async () => {
      const now = h.snapshot;
      await h.gate;
      return now;
    },
    vaConfirm: async () => {
      if (h.confirmError) throw h.confirmError;
    },
    vaSetMuted: async (muted: boolean) => {
      h.calls.push(["muted", muted]);
      if (h.muteError) throw h.muteError;
    },
    vaSetScreen: async () => {},
  },
  onVaEvent: async (cb: (e: VaEvent) => void) => onVoiceBus("va-event", cb),
}));

const sent: VaAction = {
  id: "act-1",
  kind: "send_message",
  summary: "Sent a message to the API agent",
  agentId: "a1",
  ok: true,
  detail: "Run the tests again",
  canUndo: true,
  undone: false,
};

const event = (e: Record<string, unknown>) => emitVoiceBus("va-event", e);
const relay = (e: VaRelayEvent) => emitVoiceBus("va-relay", e);
const state = (s: string) => event({ type: "state", state: s, message: null });
const caption = (role: string, text: string, itemId = text) =>
  event({ type: "caption", role, text, itemId, done: true });
const ended = (reason = "ended", error = false) => event({ type: "ended", reason, error });
const texts = () => useVa.getState().log.map((r) => (r.type === "caption" ? r.text : r.type));
const settle = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

let off = () => {};
const before = useApp.getState();

beforeEach(async () => {
  vi.useFakeTimers();
  Object.assign(h, { server: true, active: false, calls: [], log: [], startError: null, sayTaken: true });
  Object.assign(h, { undoError: null, toasts: [], cues: [] });
  Object.assign(h, { snapshot: [], gate: null, muteError: null, confirmError: null });
  vi.stubGlobal("document", { addEventListener: () => {}, removeEventListener: () => {} });
  vi.stubGlobal("window", { getSelection: () => null });
  useApp.setState({ settings: { voiceAssistant: { enabled: true, sounds: true } }, agents: {} } as never);
  off = connectVoiceAssistant();
  await settle();
});

afterEach(async () => {
  setVaRelaying(false);
  if (useVa.getState().phase !== "off") ended("ended", true);
  await settle(5000);
  off();
  useVa.getState().dismiss();
  useApp.setState({ settings: before.settings, agents: before.agents });
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** A session of this window that is listening. */
async function live(request?: string) {
  await startVoiceAssistant(request);
  await settle();
  state("listening");
}

/** The server ends it: the browser's half stops first. */
function end(reason?: string, error?: boolean) {
  h.active = false;
  setVaRelaying(false);
  ended(reason, error);
}

describe("the end of a session", () => {
  it("leaves the conversation on screen", async () => {
    await live();
    caption("user", "What's running?");
    event({ type: "action", ...sent });
    end();
    expect(useVa.getState()).toMatchObject({ visible: true, phase: "off", endedReason: "ended" });
    expect(texts()).toEqual(["What's running?", "action"]);
  });

  it("closes the panel when nothing was said", async () => {
    await live();
    end();
    expect(useVa.getState().visible).toBe(false);
    expect(h.toasts).toEqual([]);
  });

  it("says why when it wasn't the user who ended it, once", async () => {
    await live();
    end("the connection to the browser was lost");
    expect(useVa.getState().visible).toBe(true);
    ended();
    expect(useVa.getState().endedReason).toBe("the connection to the browser was lost");
  });

  it("is noticed when the server's own word for it never came", async () => {
    await live();
    caption("user", "Hello");
    h.active = false;
    setVaRelaying(false);
    relay({ type: "closed" });
    await settle(1000);
    expect(useVa.getState().phase).toBe("listening");
    await settle(1000);
    expect(useVa.getState()).toMatchObject({ phase: "off", visible: true });
  });

  it("isn't assumed after missed events while the session goes on", async () => {
    await live();
    h.snapshot = [{ type: "state", state: "listening", message: null }];
    relay({ type: "resync" });
    await settle(3000);
    expect(useVa.getState().phase).toBe("listening");
  });

  it("shows when this browser lost the server", async () => {
    await live();
    setVaRelaying(false);
    relay({ type: "lost" });
    expect(useVa.getState()).toMatchObject({ visible: true, phase: "error" });
    expect(useVa.getState().message).toContain("connection to Kvistcode's server was lost");
  });
});

describe("the conversation", () => {
  const log: VaLogEntry[] = [
    { id: "e1", at: 1, kind: "session", text: "" },
    { id: "e2", at: 2, kind: "user", text: "Long ago" },
    { id: "e3", at: 3, kind: "session", text: "" },
    { id: "e4", at: 4, kind: "user", text: "Before" },
    { id: "e5", at: 5, kind: "assistant", text: "Done before" },
  ];

  it("starts below the last one", async () => {
    h.log = log;
    await live();
    caption("user", "Now");
    expect(texts()).toEqual(["Before", "Done before", "session", "Now"]);
  });

  it("keeps only the session just before this one", async () => {
    for (const words of ["One", "Two", "Three"]) {
      await live();
      caption("user", words);
      if (words !== "Three") end();
    }
    expect(texts()).toEqual(["Two", "session", "Three"]);
  });
});

describe("typing", () => {
  it("joins the running session", async () => {
    await live();
    h.calls = [];
    expect(await sayToVoiceAssistant("  open the API agent ")).toBe(true);
    expect(h.calls).toEqual([["say", "open the API agent"]]);
  });

  it("starts a session with the text when there is none", async () => {
    expect(await sayToVoiceAssistant("What's running?")).toBe(true);
    expect(h.calls).toEqual([["start", "What's running?"]]);
    expect(useVa.getState().visible).toBe(true);
  });

  it("keeps the text when it couldn't be sent", async () => {
    h.startError = "No API key";
    expect(await sayToVoiceAssistant("Hello")).toBe(false);
    expect(h.toasts).toHaveLength(1);
    expect(await sayToVoiceAssistant("   ")).toBe(false);
  });
});

describe("actions", () => {
  it("shows an undone action in its row", async () => {
    await live();
    event({ type: "action", ...sent });
    await undoVaAction("act-1");
    expect(useVa.getState().log).toEqual([expect.objectContaining({ id: "act-1", undone: true, canUndo: false })]);
    h.undoError = "The agent has read it already.";
    await undoVaAction("act-1");
    expect(h.toasts).toHaveLength(1);
    expect(useVa.getState().log).toHaveLength(1);
  });

  it("keeps a session going past its end", async () => {
    await live();
    extendVoiceAssistant();
    expect(h.calls.at(-1)).toEqual(["extend"]);
  });
});

describe("a session in another window", () => {
  const asked: unknown[] = [];
  let offAttach = () => {};
  beforeEach(() => {
    asked.length = 0;
    offAttach = onVoiceBus("va-attach", () => asked.push("attach"));
  });
  afterEach(() => offAttach());

  it("moves here, unmuted, with its conversation", async () => {
    h.active = true;
    h.log = [
      { id: "e6", at: 1, kind: "session", text: "" },
      { id: "e7", at: 2, kind: "user", text: "Said there" },
    ];
    h.snapshot = [{ type: "state", state: "paused", message: null }];
    state("paused");
    expect(useVa.getState()).toMatchObject({ here: false, visible: false });
    toggleVoiceAssistant();
    expect(asked).toHaveLength(1);
    setVaRelaying(true);
    relay({ type: "attached", paused: true });
    await settle();
    expect(useVa.getState()).toMatchObject({ here: true, visible: true, phase: "paused" });
    expect(texts()).toEqual(["Said there"]);
    expect(h.calls).toEqual([["muted", false]]);
  });

  it("isn't stopped or announced by this one", async () => {
    await live();
    caption("user", "Hello");
    setVaRelaying(false);
    relay({ type: "moved" });
    expect(useVa.getState()).toMatchObject({ here: false, phase: "listening" });
    h.calls = [];
    h.cues = [];
    toggleVoiceAssistant();
    await settle();
    expect(h.calls).toEqual([]);
    expect(asked).toHaveLength(1);
    ended();
    expect(h.cues).toEqual([]);
    expect(useVa.getState().visible).toBe(false);
  });
});

describe("tones", () => {
  it("say when to speak, when it rests and when it ends", async () => {
    await live();
    state("speaking");
    state("listening");
    state("paused");
    end();
    expect(h.cues).toEqual(["ready", "rest"]);
  });

  it("don't say go ahead when it answers first", async () => {
    await live("What's running?");
    expect(h.cues).toEqual([]);
  });

  it("differ when something went wrong", async () => {
    await live();
    end("OpenAI closed the connection", true);
    expect(h.cues).toEqual(["ready", "failed"]);
  });

  it("can be turned off", async () => {
    useApp.setState({ settings: { voiceAssistant: { enabled: true, sounds: false } } as never });
    await live();
    end();
    expect(h.cues).toEqual([]);
  });

  it("stay quiet for another window's session", () => {
    state("connecting");
    state("listening");
    ended();
    expect(h.cues).toEqual([]);
  });
});

/** A gate for `h.gate`, and what opens it. */
function closeGate(): () => void {
  let open = () => {};
  h.gate = new Promise<void>((r) => (open = r));
  return () => {
    h.gate = null;
    open();
  };
}

describe("a start that takes a while", () => {
  it("belongs to this window from the first moment", async () => {
    const open = closeGate();
    void startVoiceAssistant();
    await settle();
    expect(useVa.getState()).toMatchObject({ phase: "connecting", here: true });
    open();
    await settle();
    expect(h.calls).toEqual([["start", null]]);
  });

  it("is stopped by a second press once it has begun", async () => {
    const asked = vi.fn();
    const offAttach = onVoiceBus("va-attach", asked);
    const open = closeGate();
    toggleVoiceAssistant();
    toggleVoiceAssistant();
    await settle();
    // Pressed before anything was sent: nothing starts.
    expect(h.calls).toEqual([]);
    toggleVoiceAssistant();
    await settle();
    toggleVoiceAssistant();
    await settle();
    expect(h.calls).toEqual([["start", null]]);
    open();
    await settle();
    expect(h.calls).toEqual([["start", null], ["stop"]]);
    expect(asked).not.toHaveBeenCalled();
    offAttach();
  });

  it('is stopped by Esc too, and isn\'t called over by a late "none"', async () => {
    const open = closeGate();
    void startVoiceAssistant();
    await settle();
    relay({ type: "none" });
    await settle();
    expect(useVa.getState().phase).toBe("connecting");
    void escapeVoiceAssistant();
    open();
    await settle();
    expect(h.calls.at(-1)).toEqual(["stop"]);
  });

  it("keeps the conversation and gives the text back when it fails", async () => {
    await live();
    caption("user", "Hello");
    end();
    h.startError = "No API key";
    expect(await sayToVoiceAssistant("And now?")).toBe(false);
    expect(useVa.getState()).toMatchObject({ visible: true, phase: "error", message: "No API key", here: false });
    expect(texts()).toEqual(["Hello"]);
    expect(h.toasts).toEqual([]);
  });
});

describe("typed words", () => {
  it("come back when the session the panel shows is gone", async () => {
    await live();
    h.calls = [];
    h.sayTaken = false;
    h.active = false;
    expect(await sayToVoiceAssistant("Hello")).toBe(false);
    await settle();
    expect(h.calls).toEqual([["say", "Hello"]]);
    expect(useVa.getState().phase).toBe("off");
  });
});

describe("ending it while the server can't be reached", () => {
  it("shows at once, and what still comes from it changes nothing", async () => {
    await live();
    caption("user", "Hello");
    setVaRelaying(false);
    relay({ type: "stopped" });
    expect(useVa.getState()).toMatchObject({ phase: "off", visible: true });
    state("listening");
    state("thinking");
    expect(useVa.getState().phase).toBe("off");
    h.active = false;
    ended();
    // The next session, another window's.
    state("connecting");
    expect(useVa.getState().phase).toBe("connecting");
  });

  it("doesn't end the next session with the last one's end", async () => {
    await live();
    setVaRelaying(false);
    relay({ type: "stopped" });
    setTimeout(() => (h.active = false), 300);
    h.calls = [];
    void startVoiceAssistant();
    await settle(100);
    expect(h.calls).toEqual([]);
    await settle(400);
    expect(h.calls).toEqual([["start", null]]);
    ended();
    expect(useVa.getState().phase).toBe("connecting");
    state("connecting");
    state("listening");
    expect(useVa.getState().phase).toBe("listening");
    ended("ended after silence");
    expect(useVa.getState().phase).toBe("off");
  });

  it("mutes here and says that the server doesn't know", async () => {
    await live();
    h.muteError = "offline";
    setVaMuted(true);
    await settle();
    expect(useVa.getState().phase).toBe("paused");
    expect(h.toasts).toHaveLength(1);
    // It never knew, so it has no unmute to report.
    h.muteError = null;
    h.snapshot = [{ type: "state", state: "listening", message: null }];
    setVaMuted(false);
    await settle();
    expect(useVa.getState().phase).toBe("listening");
  });
});

describe("after a reload or missed events", () => {
  const card = (id: string) => ({ type: "confirm_action", id, kind: "send_message", summary: id });

  it("doesn't double a caption that was being spoken", async () => {
    h.active = true;
    h.log = [
      { id: "s1", at: 1, kind: "session", text: "" },
      { id: "c1", at: 2, kind: "user", text: "Yes." },
      { id: "c2", at: 3, kind: "assistant", text: "I'm star" },
    ];
    h.snapshot = [{ type: "state", state: "speaking", message: null }];
    setVaRelaying(true);
    relay({ type: "attached", paused: false });
    caption("assistant", "I'm starting", "c2");
    await settle();
    caption("assistant", "I'm starting it.", "c2");
    caption("user", "Yes.", "c3");
    expect(texts()).toEqual(["Yes.", "I'm starting it.", "Yes."]);
  });

  it("brings back an open card, the warning and the model, without a tone", async () => {
    await live();
    event(card("gone"));
    event(card("answered"));
    h.cues = [];
    h.snapshot = [
      { type: "state", state: "paused", message: null },
      { type: "model", model: "gpt-live-1.2" },
      { type: "usage", elapsedSecs: 550, costUsd: 1 },
      { type: "ending_soon", secs: 50 },
      card("answered"),
      card("open"),
    ];
    answerVaConfirm("answered", true);
    relay({ type: "resync" });
    await settle();
    expect(useVa.getState()).toMatchObject({ phase: "paused", model: "gpt-live-1.2", endsAtSecs: 600 });
    expect(useVa.getState().confirms.map((c) => c.id)).toEqual(["open"]);
    expect(h.cues).toEqual([]);
  });

  it("brings a card back whose answer didn't arrive", async () => {
    await live();
    event(card("c"));
    h.confirmError = "offline";
    answerVaConfirm("c", true);
    await settle();
    h.snapshot = [{ type: "state", state: "listening", message: null }, card("c")];
    relay({ type: "resync" });
    await settle();
    expect(useVa.getState().confirms).toHaveLength(1);
  });

  it("believes what it hears over an answer that is older", async () => {
    await live();
    h.snapshot = [{ type: "state", state: "listening", message: null }];
    const open = closeGate();
    relay({ type: "resync" });
    state("thinking");
    event(card("new"));
    open();
    await settle();
    expect(useVa.getState().phase).toBe("thinking");
    expect(useVa.getState().confirms).toHaveLength(1);
  });
});

describe("a session elsewhere after one ended here", () => {
  it("is shown as its own, below the old conversation", async () => {
    await live();
    caption("user", "Here");
    end();
    state("connecting");
    state("listening");
    caption("user", "There");
    expect(useVa.getState()).toMatchObject({ phase: "listening", here: false, endedReason: null });
    expect(texts()).toEqual(["Here", "session", "There"]);
  });
});

describe("the wake phrase's microphone", () => {
  it("is let go when no session starts here, and only then", async () => {
    const unused = vi.fn();
    const offUnused = onVoiceBus("va-wake-unused", unused);
    h.active = true;
    await wakeVoiceAssistant(null);
    expect(unused).toHaveBeenCalledTimes(1);
    h.active = false;
    await wakeVoiceAssistant(null);
    await wakeVoiceAssistant(null);
    expect(unused).toHaveBeenCalledTimes(1);
    expect(h.calls).toEqual([["start", null]]);
    offUnused();
  });
});
