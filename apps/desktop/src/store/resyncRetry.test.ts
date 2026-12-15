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
  agents: {},
  items: {},
  boot: vi.fn(() => Promise.resolve()),
  applyEvents: vi.fn(),
  ensureItems: vi.fn(),
};
// Each boot answers with the next outcome: an error message, or null for a load that worked.
const outcomes: (string | null)[] = [];
state.boot.mockImplementation(() => {
  const error = outcomes.length ? outcomes.shift()! : null;
  if (error) state.bootError = error;
  else Object.assign(state, { booted: true, bootError: null });
  return Promise.resolve();
});
vi.mock("./app", () => ({
  useApp: { getState: () => state, setState: vi.fn() },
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
    outcomes.length = 0;
    Object.assign(state, { booted: true, bootError: null });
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
});
