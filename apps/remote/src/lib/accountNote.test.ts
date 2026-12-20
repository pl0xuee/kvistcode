import { describe, expect, it } from "vitest";
import { accountNote } from "./meta";

describe("accountNote", () => {
  it("keeps a label that says something", () => {
    expect(accountNote({ name: "Work", label: "Claude Max 20x" })).toBe("Claude Max 20x");
  });

  it("drops one that only repeats the name, or is empty", () => {
    expect(accountNote({ name: "Cursor", label: "cursor" })).toBeNull();
    expect(accountNote({ name: "Google", label: "Google account" })).toBeNull();
    expect(accountNote({ name: "ChatGPT", label: "Logged in using ChatGPT" })).toBeNull();
    expect(accountNote({ name: "Work", label: "Logged in using ChatGPT" })).toBe("Logged in using ChatGPT");
    expect(accountNote({ name: "Work", label: "  " })).toBeNull();
    expect(accountNote({ name: "Work", label: null })).toBeNull();
  });
});
