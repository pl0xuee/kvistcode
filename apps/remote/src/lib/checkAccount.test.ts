import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Backend } from "./api";
import { ApiError } from "./api";

const request = vi.fn();
const toastError = vi.fn();
const backend = { kind: "http", request } as unknown as Backend;
vi.mock("./controller", () => ({
  activeBackend: () => backend,
  toastError: (...a: unknown[]) => toastError(...a),
  handleAuthError: (e: unknown) => e instanceof ApiError && e.isUnauthorized,
}));

const { checkAccount } = await import("./phoneActions");
const { getState, setState, initialState } = await import("./store");

import type { RemoteAccount } from "./types";

const out: RemoteAccount = { id: "acc-1", name: "Work", provider: "claude", color: "#4FC3F7", label: null, loggedIn: false, error: null, usage: null };

beforeEach(() => {
  request.mockReset();
  toastError.mockReset();
  setState({ ...initialState, accounts: { [out.id]: out } });
});

describe("Check again", () => {
  it("asks the server and shows the account as it answers", async () => {
    let busyMeanwhile = false;
    request.mockImplementation(async () => {
      busyMeanwhile = !!getState().busy["check:acc-1"];
      return { ...out, loggedIn: true, label: "Claude Max" };
    });
    await checkAccount("acc-1");
    expect(request).toHaveBeenCalledWith("POST", "/api/accounts/acc-1/check", undefined, expect.objectContaining({ timeoutMs: expect.any(Number) }));
    expect(busyMeanwhile).toBe(true);
    expect(getState().accounts["acc-1"]).toMatchObject({ loggedIn: true, label: "Claude Max" });
    expect(getState().busy).toEqual({});
  });

  it("says an older server can't do it, and keeps the account as it was", async () => {
    request.mockRejectedValue(new ApiError(404, null));
    await checkAccount("acc-1");
    expect(toastError).toHaveBeenCalledWith("Couldn't check the account", expect.objectContaining({ message: expect.stringMatching(/Update Kvistcode/) }));
    expect(getState().accounts["acc-1"]).toEqual(out);
    expect(getState().busy).toEqual({});
  });

  it("passes the server's own error on", async () => {
    const e = new ApiError(404, "Account not found");
    request.mockRejectedValue(e);
    await checkAccount("acc-1");
    expect(toastError).toHaveBeenCalledWith("Couldn't check the account", e);
  });
});
