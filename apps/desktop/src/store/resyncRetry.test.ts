import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Served by kvistcode-server: a resync whose state load fails is tried again, so the page doesn't stay stale.
let firstConnect: () => void = () => {};
let resync: () => void = () => {};
vi.mock("@/lib/host", () => ({ host: "server" }));
vi.mock("@/lib/server/transport", () => ({
  onServerResync: (cb: () => void) => {
    resync = cb;
    return () => {};
  },
  onServerFirstConnect: (cb: () => void) => {
    firstConnect = cb;
    return () => {};
  },
}));
vi.mock("@/lib/api", () => ({ onKvistcodeEvent: () => Promise.resolve(() => {}) }));
const state = {
  booted: false,
  bootError: null as string | null,
  agents: {} as Record<string, unknown>,
  items: {} as Record<string, unknown[]>,
  itemsError: {} as Record<string, string>,
  boot: vi.fn(() => Promise.resolve()),
  applyEvents: vi.fn(),
  ensureItems: vi.fn((_id: string, _force?: boolean) => Promise.resolve()),
};
// Store subscribers, told after every change (as zustand's `set` does).
const listeners = new Set<(s: typeof state) => void>();
const changed = () => {
  for (const fn of [...listeners]) fn(state);
};
// Each boot answers with the next outcome: an error message, or null for a load that worked.
const outcomes: (string | null)[] = [];
state.boot.mockImplementation(() => {
  const error = outcomes.length ? outcomes.shift()! : null;
  if (error) state.bootError = error;
  else Object.assign(state, { booted: true, bootError: null });
  changed();
  return Promise.resolve();
});
vi.mock("./app", () => ({
  useApp: {
    getState: () => state,
    setState: vi.fn(),
    subscribe: (fn: (s: typeof state) => void) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
  },
  onAgentRemoved: vi.fn(),
}));
vi.mock("./ui", () => ({ useUi: { getState: () => ({}), setState: vi.fn() } }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { dismiss: vi.fn() }) }));
vi.mock("@/lib/actions", () => ({ switchAccount: vi.fn(), switchCandidates: () => [] }));
vi.mock("@/lib/terminal-bus", () => ({ routeTerminalOutput: vi.fn(), routeTerminalExit: vi.fn() }));
vi.mock("@/lib/scheduleEvents", () => ({ publishScheduleEvent: vi.fn() }));
vi.mock("@/lib/helpers", () => ({ tileNeighbour: () => null }));

const { connectEvents } = await import("./events");

describe("a resync that couldn't load the state", () => {
  let off: () => void;
  let onVisible: () => void = () => {};
  const doc = {
    hidden: false,
    addEventListener: (_: string, fn: () => void) => (onVisible = fn),
    removeEventListener: () => {},
  };
  beforeEach(() => {
    vi.useFakeTimers();
    state.boot.mockClear();
    state.ensureItems.mockReset();
    outcomes.length = 0;
    Object.assign(state, { booted: true, bootError: null, agents: {}, items: {}, itemsError: {} });
    doc.hidden = false;
    vi.stubGlobal("document", doc);
    off = connectEvents();
  });
  afterEach(() => {
    off();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("tries again, backing off, until a load works", async () => {
    outcomes.push("network down", "network down");
    resync();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.boot).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(state.boot).toHaveBeenCalledTimes(2);
    // The second failure waits twice as long.
    await vi.advanceTimersByTimeAsync(2000);
    expect(state.boot).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2000);
    expect(state.boot).toHaveBeenCalledTimes(3);
    expect(state.bootError).toBeNull();
    // Loaded: no more tries.
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.boot).toHaveBeenCalledTimes(3);
  });

  it("waits for a hidden window to show before trying again", async () => {
    outcomes.push("network down");
    resync();
    await vi.advanceTimersByTimeAsync(0);
    doc.hidden = true;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.boot).toHaveBeenCalledTimes(1);
    doc.hidden = false;
    onVisible();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.boot).toHaveBeenCalledTimes(2);
  });

  it("stops trying once the page is closed", async () => {
    outcomes.push("network down");
    resync();
    await vi.advanceTimersByTimeAsync(0);
    off();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.boot).toHaveBeenCalledTimes(1);
  });

  it("a first boot that failed is tried again when the stream connects", async () => {
    Object.assign(state, { booted: false, bootError: "server not ready" });
    firstConnect();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.boot).toHaveBeenCalledTimes(1);
    expect(state.booted).toBe(true);
  });

  it("a first boot that fails after the stream connected is tried again too", async () => {
    Object.assign(state, { booted: false, bootError: null });
    // The stream answers first, while the page's own first boot is still out: nothing to do yet.
    firstConnect();
    expect(state.boot).not.toHaveBeenCalled();
    // Then that boot (App's, not a resync's) fails.
    outcomes.push("server not ready", "server not ready");
    await state.boot();
    expect(state.boot).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(state.boot).toHaveBeenCalledTimes(2);
    // A second failure waits twice as long, once (no extra try from the store change).
    await vi.advanceTimersByTimeAsync(3999);
    expect(state.boot).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(state.boot).toHaveBeenCalledTimes(3);
    expect(state.booted).toBe(true);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.boot).toHaveBeenCalledTimes(3);
  });

  it("a failed Try again doesn't add a second timer", async () => {
    Object.assign(state, { booted: false, bootError: null });
    outcomes.push("server not ready", "server not ready");
    await state.boot();
    // The user presses Try again before the retry: it fails too.
    await vi.advanceTimersByTimeAsync(500);
    await state.boot();
    await vi.advanceTimersByTimeAsync(1500);
    expect(state.boot).toHaveBeenCalledTimes(3);
    expect(state.booted).toBe(true);
  });

  it("an open conversation that couldn't load again is tried again, alone, until it loads", async () => {
    Object.assign(state, {
      agents: { a: {}, b: {} },
      items: { a: [], b: [] },
    });
    const fails = ["b", "b"];
    state.ensureItems.mockImplementation((id: string) => {
      const i = fails.indexOf(id);
      if (i >= 0) {
        fails.splice(i, 1);
        state.itemsError[id] = "network down";
      } else delete state.itemsError[id];
      return Promise.resolve();
    });
    resync();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.ensureItems.mock.calls).toEqual([
      ["a", true],
      ["b", true],
    ]);
    state.ensureItems.mockClear();
    await vi.advanceTimersByTimeAsync(2000);
    // Only the conversation that failed, and no new state load.
    expect(state.ensureItems.mock.calls).toEqual([["b", true]]);
    expect(state.boot).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(4000);
    expect(state.ensureItems).toHaveBeenCalledTimes(2);
    expect(state.itemsError.b).toBeUndefined();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.ensureItems).toHaveBeenCalledTimes(2);
  });

  it("drops a conversation that was closed or deleted before its next try", async () => {
    Object.assign(state, { agents: { b: {} }, items: { b: [] } });
    state.ensureItems.mockImplementation((id: string) => {
      state.itemsError[id] = "network down";
      return Promise.resolve();
    });
    resync();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.ensureItems).toHaveBeenCalledTimes(1);
    // Its conversation was dropped from memory meanwhile.
    state.items = {};
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.ensureItems).toHaveBeenCalledTimes(1);
  });
});
