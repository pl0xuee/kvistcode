import { beforeEach, describe, expect, it } from "vitest";
import { clearLaunched } from "./draftRestore";
import { forgetUnsentPrompt, initialPrompt, keepUnsentPrompt } from "./newAgentDraft";

describe("clearLaunched (the prompt box after its agents started)", () => {
  it("empties the box when nothing was typed meanwhile", () => {
    expect(clearLaunched("fix the login bug", "fix the login bug")).toBe("");
  });
  it("keeps what was typed after the prompt while the agents started", () => {
    const typed = "fix the login bug\n\nthen the signup page";
    expect(clearLaunched(typed, "fix the login bug")).toBe("then the signup page");
  });
  it("keeps an edited prompt whole", () => {
    expect(clearLaunched("fix the logout bug", "fix the login bug")).toBe("fix the logout bug");
    expect(clearLaunched("", "fix the login bug")).toBe("");
  });
});

describe("the New agent dialog closed while its agents start", () => {
  beforeEach(() => keepUnsentPrompt(""));

  it("doesn't offer the launched prompt as not sent", () => {
    // Closing mid-launch keeps the box's text; the launch goes through afterwards.
    keepUnsentPrompt("Refactor the parser");
    forgetUnsentPrompt("Refactor the parser");
    expect(initialPrompt(undefined)).toBe("");
  });

  it("keeps what was typed after it, and an earlier draft", () => {
    keepUnsentPrompt("Refactor the parser\nand the lexer");
    forgetUnsentPrompt("Refactor the parser");
    expect(initialPrompt(undefined)).toBe("and the lexer");

    // A template's own prompt launched: an unrelated draft from before stays.
    keepUnsentPrompt("old idea");
    forgetUnsentPrompt("Write the release notes");
    expect(initialPrompt(undefined)).toBe("old idea");
  });
});
