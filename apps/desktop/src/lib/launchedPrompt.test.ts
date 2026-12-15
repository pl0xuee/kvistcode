import { beforeEach, describe, expect, it } from "vitest";
import { clearLaunched } from "./draftRestore";
import {
  initialPrompt,
  keepUnsentPrompt,
  launchStarting,
  onPromptReturned,
  returnUnsentPrompt,
} from "./newAgentDraft";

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
    const over = launchStarting("Refactor the parser");
    keepUnsentPrompt("Refactor the parser");
    over();
    expect(initialPrompt(undefined)).toBe("");
  });

  it("keeps what was typed after it, and an earlier draft", () => {
    const over = launchStarting("Refactor the parser");
    keepUnsentPrompt("Refactor the parser\nand the lexer");
    over();
    expect(initialPrompt(undefined)).toBe("and the lexer");

    // A template's own prompt launched: an unrelated draft from before stays.
    keepUnsentPrompt("old idea");
    const template = launchStarting("Write the release notes");
    template();
    expect(initialPrompt(undefined)).toBe("old idea");
  });

  it("isn't offered by a dialog opened again while it starts, nor kept by that dialog's close", () => {
    // Launch, then Esc while the agents start: the close keeps the box's text.
    const over = launchStarting("Fix the login bug");
    keepUnsentPrompt("Fix the login bug");
    // Opened again before the launch answers: the prompt isn't "Not sent last time".
    expect(initialPrompt(undefined)).toBe("");
    // That dialog closes (with a box still holding it, say) before or after the launch answers.
    keepUnsentPrompt("Fix the login bug");
    over();
    expect(initialPrompt(undefined)).toBe("");
    // Typed again on purpose once the launch is over: that is a new draft.
    keepUnsentPrompt("Fix the login bug");
    expect(initialPrompt(undefined)).toBe("Fix the login bug");
  });

  it("forgets the launch once, and only that one", () => {
    const one = launchStarting("same prompt");
    const two = launchStarting("same prompt");
    one();
    one();
    keepUnsentPrompt("same prompt");
    expect(initialPrompt(undefined)).toBe("");
    two();
    expect(initialPrompt(undefined)).toBe("");
  });

  it("comes back when nothing started", () => {
    const over = launchStarting("Fix the login bug");
    keepUnsentPrompt("Fix the login bug");
    over();
    returnUnsentPrompt("Fix the login bug");
    expect(initialPrompt(undefined)).toBe("Fix the login bug");
    // In front of a draft left since, without doubling it.
    keepUnsentPrompt("then the signup page");
    returnUnsentPrompt("Fix the login bug");
    expect(initialPrompt(undefined)).toBe("Fix the login bug\n\nthen the signup page");
    returnUnsentPrompt("Fix the login bug");
    expect(initialPrompt(undefined)).toBe("Fix the login bug\n\nthen the signup page");
  });

  it("comes back into the dialog open now, not over what it will keep", () => {
    const got: string[] = [];
    const off = onPromptReturned((p) => got.push(p));
    returnUnsentPrompt("Fix the login bug");
    returnUnsentPrompt("  ");
    expect(got).toEqual(["Fix the login bug"]);
    expect(initialPrompt(undefined)).toBe("");
    off();
    returnUnsentPrompt("Fix the login bug");
    expect(got).toHaveLength(1);
    expect(initialPrompt(undefined)).toBe("Fix the login bug");
  });
});
