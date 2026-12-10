import { afterEach, describe, expect, it, vi } from "vitest";
import { forgetHost, setHeadless } from "./host";
import { accountProblem } from "./newAgent";
import type { RemoteAccount } from "./types";
import { serverSignInHint, signInLabel, signInReason, usageState } from "./usage";

// The controller reads the page address when it loads.
vi.stubGlobal("location", { hash: "", search: "", pathname: "/" });
const { toRemoteAccount } = await import("./controller");

const account = (over: Partial<RemoteAccount> = {}): RemoteAccount => ({
  id: "a",
  name: "Work",
  provider: "claude",
  color: "#4FC3F7",
  label: null,
  authKind: "oauth",
  ...over,
});

describe("an account that can't be used", () => {
  afterEach(() => forgetHost());

  it("is 'Not set up' when its tool isn't installed, else 'Signed out'", () => {
    expect(signInLabel(account({ loggedIn: false, notSetUp: true }))).toBe("Not set up");
    expect(signInLabel(account({ loggedIn: false }))).toBe("Signed out");
    expect(signInLabel(account({ loggedIn: true }))).toBeNull();
    // Not checked yet (or an older server) is neither.
    expect(signInLabel(account({ loggedIn: null }))).toBeNull();
    expect(signInLabel(account())).toBeNull();
    expect(usageState(account({ notSetUp: true }))).toBe("signed_out");
  });

  it("says the check's own reason, or a plain default", () => {
    expect(signInReason(account({ loggedIn: false, error: "Not signed in with Google yet" }))).toBe("Not signed in with Google yet");
    expect(signInReason(account({ loggedIn: false, error: "  " }))).toBe("Sign in again in Kvistcode on your computer to use this account.");
    expect(signInReason(account({ loggedIn: false, notSetUp: true, error: "Claude Code is not installed on this machine" }))).toBe(
      "Claude Code is not installed on this machine",
    );
    expect(signInReason(account({ loggedIn: false, notSetUp: true }))).toBe("Not installed on your computer yet.");
    expect(signInReason(account({ loggedIn: true, error: "old problem" }))).toBeNull();
    expect(signInReason(account({ loggedIn: null }))).toBeNull();
  });

  it("is worded for the server on a headless one", () => {
    setHeadless(true);
    expect(signInReason(account({ loggedIn: false }))).toBe("Sign in again on the server to use this account.");
    expect(signInReason(account({ loggedIn: false, notSetUp: true }))).toBe("Not installed on the server yet.");
    expect(accountProblem(account({ loggedIn: false, notSetUp: true }))).toBe("This account isn't set up: its tool isn't installed on the server yet.");
  });

  it("points a headless server to its sign-in command where there is one", () => {
    const out = account({ loggedIn: false });
    expect(serverSignInHint(out, true)).toBe("To sign in, run kvistcode-server --sign-in claude on the server.");
    expect(serverSignInHint({ ...out, provider: "gemini" }, true)).toContain("--sign-in gemini");
    expect(serverSignInHint(out, false)).toBeNull();
    expect(serverSignInHint({ ...out, provider: "grok" }, true)).toBeNull();
    expect(serverSignInHint({ ...out, authKind: "api_key" }, true)).toBeNull();
    expect(serverSignInHint({ ...out, notSetUp: true }, true)).toBeNull();
    expect(serverSignInHint(account({ loggedIn: true }), true)).toBeNull();
  });

  it("keeps 'not set up' from the live account event", () => {
    const a = toRemoteAccount({ id: "x", name: "X", provider: "codex", status: { loggedIn: false, notSetUp: true, error: "Codex CLI is not installed on this machine" } });
    expect(a?.notSetUp).toBe(true);
    expect(signInLabel(a!)).toBe("Not set up");
    expect(toRemoteAccount({ id: "x", name: "X", provider: "codex", status: { loggedIn: false } })).not.toHaveProperty("notSetUp");
  });
});
