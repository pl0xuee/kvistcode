import { describe, expect, it } from "vitest";
import { accountError, settingsTarget } from "./errorActions";

describe("accountError", () => {
  it("knows sign-in trouble", () => {
    expect(accountError("Sign-in required: open Accounts and sign in to this account: 401 Unauthorized")).toBe("auth");
    expect(accountError("Invalid API key · Please run /login")).toBe("auth");
    expect(accountError("Gemini API key is missing or not configured.")).toBe("auth");
  });
  it("knows a used-up quota", () => {
    expect(accountError("You exceeded your current quota, please check your plan")).toBe("quota");
    expect(accountError("Your credit balance is too low to access the Anthropic API.")).toBe("quota");
    expect(accountError("HTTP 429 Too Many Requests")).toBe("quota");
  });
  it("leaves other errors alone", () => {
    expect(accountError("The agent stopped.\nlast line of stderr")).toBeNull();
    expect(accountError("Codex CLI is not installed. Install it from Settings → Providers.")).toBeNull();
    expect(accountError("ENOENT: no such file, open 'src/authorize.ts'")).toBeNull();
  });
});

describe("settingsTarget", () => {
  it("finds the page an error names", () => {
    expect(settingsTarget("Codex CLI is not installed. Install it from Settings → Providers.")).toBe("providers");
    expect(settingsTarget("Set a limit in Settings > Models & spending.")).toBe("models");
    expect(settingsTarget("Updates wait for a click in Settings → Agent tools.")).toBe("tools");
    expect(settingsTarget("Free some space (Settings → Storage).")).toBe("storage");
  });
  it("is null when the error names no place", () => {
    expect(settingsTarget("The agent stopped.")).toBeNull();
    expect(settingsTarget("Check your settings and try again")).toBeNull();
    expect(settingsTarget("Settings → Nowhere")).toBeNull();
  });
});
