import { describe, expect, it } from "vitest";
import { skipAskingReason, skipAskingReasonOn } from "./fullAccess";
import { NEEDS_FULL } from "./transport";

describe("skipAskingReasonOn", () => {
  const config = (level: "phone" | "full") => ({ token: "t", level, commands: {} });

  it("lets the app and the mock do everything", () => {
    expect(skipAskingReasonOn("tauri", null)).toBeUndefined();
    expect(skipAskingReasonOn("mock", config("phone"))).toBeUndefined();
  });

  it("needs a browser paired with full access on the server", () => {
    expect(skipAskingReasonOn("server", config("phone"))).toBe(NEEDS_FULL);
    expect(skipAskingReasonOn("server", null)).toBe(NEEDS_FULL);
    expect(skipAskingReasonOn("server", config("full"))).toBeUndefined();
  });

  it("keeps what is on already (tests run on the mock host)", () => {
    expect(skipAskingReason(true)).toBeUndefined();
    expect(skipAskingReason()).toBeUndefined();
  });
});
