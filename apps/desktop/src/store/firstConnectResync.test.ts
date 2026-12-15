import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Served by kvistcode-server: the first stream connection reloads state loaded before it.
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
const boot = vi.fn(() => Promise.resolve());
const state = { booted: false, agents: {}, items: {}, boot, applyEvents: vi.fn(), ensureItems: vi.fn() };
vi.mock("./app", () => ({
  useApp: { getState: () => state, setState: vi.fn(), subscribe: () => () => {} },
  onAgentRemoved: vi.fn(),
}));
vi.mock("./ui", () => ({ useUi: { getState: () => ({}), setState: vi.fn() } }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { dismiss: vi.fn() }) }));
vi.mock("@/lib/actions", () => ({ switchAccount: vi.fn(), switchCandidates: () => [] }));
vi.mock("@/lib/terminal-bus", () => ({ routeTerminalOutput: vi.fn(), routeTerminalExit: vi.fn() }));
vi.mock("@/lib/scheduleEvents", () => ({ publishScheduleEvent: vi.fn() }));
vi.mock("@/lib/helpers", () => ({ tileNeighbour: () => null }));

const { connectEvents } = await import("./events");

describe("the event stream's first connection", () => {
  let off: () => void;
  beforeEach(() => {
    boot.mockClear();
    vi.stubGlobal("document", { hidden: false, addEventListener: () => {}, removeEventListener: () => {} });
    off = connectEvents();
  });
  afterEach(() => {
    off();
    vi.unstubAllGlobals();
  });

  it("loads the state again when it was loaded before the stream was up", () => {
    state.booted = true;
    firstConnect();
    expect(boot).toHaveBeenCalledTimes(1);
  });

  it("doesn't boot a second time while the first boot is still out", () => {
    state.booted = false;
    firstConnect();
    expect(boot).not.toHaveBeenCalled();
  });

  it("a reconnect still resyncs", () => {
    state.booted = true;
    resync();
    expect(boot).toHaveBeenCalledTimes(1);
  });
});
