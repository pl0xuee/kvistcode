import { describe, expect, it, vi } from "vitest";
import type { TimelineItem } from "@/lib/types";
import {
  PROMPT_SENT_EVENT,
  SENT_WINDOW_MS,
  anchorPad,
  anchorsPrompt,
  announcePromptSent,
  jumpLabel,
  sentRecently,
  trimmedPad,
} from "./anchor";

const user = (midTurn = false) =>
  ({ id: "u", ts: 0, kind: "user_message", text: "hi", midTurn }) as unknown as TimelineItem;
const msg = () => ({ id: "m", ts: 0, kind: "agent_message", text: "ok" }) as unknown as TimelineItem;

describe("anchorPad", () => {
  it("makes room for the prompt to reach the top while the reply is short", () => {
    // Prompt at 1000, a 600px view, 1200px of content: 400px more is needed below.
    expect(anchorPad(1000, 600, 1200)).toBe(400);
  });
  it("shrinks as the reply grows, and is 0 once the content reaches that far", () => {
    expect(anchorPad(1000, 600, 1500)).toBe(100);
    expect(anchorPad(1000, 600, 1600)).toBe(0);
    expect(anchorPad(1000, 600, 4000)).toBe(0);
  });
  it("rounds up to whole pixels", () => {
    expect(anchorPad(10.2, 100, 100)).toBe(11);
  });
});

describe("anchorsPrompt", () => {
  it("anchors a prompt you sent that starts a turn", () => {
    expect(anchorsPrompt(user(), true)).toBe(true);
  });
  it("leaves prompts you did not send, and messages sent into a running turn, alone", () => {
    expect(anchorsPrompt(user(), false)).toBe(false);
    expect(anchorsPrompt(user(true), true)).toBe(false);
    expect(anchorsPrompt(msg(), true)).toBe(false);
    expect(anchorsPrompt(undefined, true)).toBe(false);
  });
});

describe("jumpLabel", () => {
  it("says what is new and what waits", () => {
    expect(jumpLabel(false, 0)).toBe("Jump to latest");
    expect(jumpLabel(true, 0)).toBe("New activity, jump to latest");
    expect(jumpLabel(false, 2)).toBe("Jump to latest, 2 queued");
  });
});

describe("anchoring only what you just sent", () => {
  it("anchors only a prompt sent from this window, never a queued, phone or scheduled one", () => {
    // `sent` is false for anything that didn't come from this pane's send button.
    expect(anchorsPrompt(user(), false)).toBe(false);
    expect(anchorsPrompt(user(), true)).toBe(true);
  });
  it("forgets a send after a while, so a later prompt doesn't anchor", () => {
    expect(sentRecently(null, 1000)).toBe(false);
    expect(sentRecently(1000, 1000)).toBe(true);
    expect(sentRecently(1000, 1000 + SENT_WINDOW_MS - 1)).toBe(true);
    expect(sentRecently(1000, 1000 + SENT_WINDOW_MS)).toBe(false);
    // A clock that went backwards (a stale stamp from another page) doesn't count.
    expect(sentRecently(5000, 1000)).toBe(false);
  });
  it("tells this agent's conversation that you sent it something", () => {
    // Tests run without a DOM: a bare EventTarget stands in for the window.
    const target = new EventTarget();
    vi.stubGlobal("window", target);
    const seen: unknown[] = [];
    target.addEventListener(PROMPT_SENT_EVENT, (e) => seen.push((e as CustomEvent).detail));
    announcePromptSent("a-1");
    vi.unstubAllGlobals();
    expect(seen).toEqual(["a-1"]);
  });
});

describe("anchorPad with short content", () => {
  it("puts the prompt at the top in one step when everything fits in the view", () => {
    // 300px of content in a 600px view, prompt at 200: the content must reach 800, so 500px of room.
    // (Measuring the content, not scrollHeight, which never drops below the view.)
    expect(anchorPad(200, 600, 300)).toBe(500);
    expect(anchorPad(200, 600, 300)).toBe(anchorPad(200, 600, 300));
  });
});

describe("trimmedPad", () => {
  it("keeps only the room still on screen once the anchor lets go, so nothing jumps", () => {
    expect(trimmedPad(400, 250)).toBe(250);
    expect(trimmedPad(400, 0)).toBe(0);
    expect(trimmedPad(400, -100)).toBe(0);
  });
  it("never grows the room back", () => {
    expect(trimmedPad(100, 600)).toBe(100);
  });
  it("rounds to whole pixels", () => {
    expect(trimmedPad(400, 10.2)).toBe(11);
  });
});
