import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Backend } from "./api";

const request = vi.fn();
const backend = { kind: "http", request } as unknown as Backend;
vi.mock("./controller", () => ({
  activeBackend: () => backend,
  toastError: () => {},
  handleAuthError: () => false,
}));

const { loadUsage, setUsageDays } = await import("./phoneActions");
const { getState, setState, initialState } = await import("./store");

const row = { day: "2026-12-19", provider: "claude", accountId: "a", projectPath: "/p", model: "Opus", usd: 1, tokens: 10, turns: 1, deleted: false };

beforeEach(() => {
  request.mockReset();
  setState({ ...initialState, session: { scope: "owner" } as never });
});

describe("usage history", () => {
  it("reads the chosen period and keeps the log with it", async () => {
    request.mockResolvedValue({ accounts: [], budget: null, at: 1, history: [row] });
    await loadUsage();
    expect(request).toHaveBeenCalledWith("GET", "/api/usage?days=7");
    expect(getState().usageHistory).toEqual({ days: 7, rows: [row] });
  });

  it("reads again when the period changes while a read is out", async () => {
    let release: () => void = () => {};
    request.mockImplementationOnce(() => new Promise((r) => (release = () => r({ accounts: [], budget: null, at: 1, history: [] }))));
    request.mockResolvedValue({ accounts: [], budget: null, at: 2, history: [row] });
    const first = loadUsage();
    setUsageDays(30);
    release();
    await first;
    await vi.waitFor(() => expect(getState().usageHistory).toEqual({ days: 30, rows: [row] }));
    expect(request.mock.calls.map((c) => c[1])).toEqual(["/api/usage?days=7", "/api/usage?days=30"]);
  });

  it("shows no log from a computer that doesn't send one", async () => {
    request.mockResolvedValue({ accounts: [], budget: null, at: 1 });
    await loadUsage();
    expect(getState().usageHistory).toBeNull();
  });
});
