import { describe, expect, it } from "vitest";
import type { TimelineItem } from "@/lib/types";
import { anchorPad, anchorsPrompt, jumpLabel } from "./anchor";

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
  it("anchors a prompt that starts a turn while following", () => {
    expect(anchorsPrompt(user(), true)).toBe(true);
  });
  it("never pulls a reader who scrolled up, and leaves messages sent into a running turn alone", () => {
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
