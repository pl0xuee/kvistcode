import { describe, expect, it, vi } from "vitest";
import type { TimelineItem } from "@/lib/types";
import {
  ANCHOR_SETTLE_MS,
  PROMPT_SENT_EVENT,
  SENT_WINDOW_MS,
  anchorPad,
  anchorSettled,
  anchorsPrompt,
  announcePromptSent,
  heldTop,
  jumpLabel,
  promptAfter,
  releasedPad,
  sendSurvives,
  sentRecently,
  sentStamp,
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
    announcePromptSent("a-1", true);
    announcePromptSent("a-1", false, true);
    vi.unstubAllGlobals();
    expect(seen).toEqual([
      { agentId: "a-1", startsTurn: true },
      { agentId: "a-1", startsTurn: false, failed: true },
    ]);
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

describe("releasedPad", () => {
  it("keeps only the room still on screen once the anchor lets go, so nothing jumps", () => {
    // A 600px view at 1000 over content ending at 1350: 250px of room is on screen.
    expect(releasedPad(1000, 600, 1350)).toBe(250);
    expect(releasedPad(1000, 600, 1600)).toBe(0);
    expect(releasedPad(1000, 600, 1700)).toBe(0);
  });
  it("grows when the content above shrinks, so the view keeps its place", () => {
    // The turn's steps fold away (content ends 200px sooner): the room makes up for it.
    expect(releasedPad(1000, 600, 1150)).toBe(450);
  });
  it("rounds to whole pixels", () => {
    expect(releasedPad(0, 10.2, 0)).toBe(11);
  });
});

describe("heldTop", () => {
  it("puts back a view the browser clamped when the content shrank under it", () => {
    // Was at 1000; the content shrank and the end is now 800, where the browser left the view.
    expect(heldTop(800, 1000, 800)).toBe(1000);
  });
  it("leaves a view that moved on purpose, or down, where it is", () => {
    // Moved up by a find or a jump: not at the end.
    expect(heldTop(300, 1000, 800)).toBe(300);
    expect(heldTop(1200, 1000, 1200)).toBe(1200);
    expect(heldTop(1000, 1000, 1000)).toBe(1000);
  });
});

describe("sentStamp", () => {
  const sent = (startsTurn: boolean, failed = false) => ({ agentId: "a", startsTurn, failed });
  it("counts a send that starts a turn", () => {
    expect(sentStamp(null, sent(true), false, 500)).toBe(500);
    expect(sentStamp(100, sent(true), false, 500)).toBe(500);
  });
  it("never counts a message queued behind (or sent into) a running turn", () => {
    // The composer says so, and the conversation sees the turn too.
    expect(sentStamp(null, sent(false), true, 500)).toBe(null);
    expect(sentStamp(null, sent(false), false, 500)).toBe(null);
    expect(sentStamp(null, sent(true), true, 500)).toBe(null);
    // An earlier send that starts a turn and hasn't landed yet still counts.
    expect(sentStamp(100, sent(false), true, 500)).toBe(100);
  });
  it("forgets a send that failed", () => {
    expect(sentStamp(100, sent(true, true), false, 500)).toBe(null);
  });
  it("so the queued message that runs when the turn ends is not anchored", () => {
    // Queued while working: no stamp, so the prompt that lands after the turn is not yours to anchor.
    const at = sentStamp(null, sent(false), true, 1000);
    expect(anchorsPrompt(user(), sentRecently(at, 3000))).toBe(false);
    // Sent to an idle agent: anchored.
    const now = sentStamp(null, sent(true), false, 1000);
    expect(anchorsPrompt(user(), sentRecently(now, 1200))).toBe(true);
  });
});

describe("heldTop with what is on screen moving", () => {
  it("keeps the clamp when a row above the view shrank (what you see moved up with it)", () => {
    // Was at 1000; a row above shrank by 150 and the browser clamped the view to 850, keeping what was seen.
    expect(heldTop(850, 1000, 850, -150)).toBe(850);
  });
  it("puts back only what shrank below the view", () => {
    // 50 shrank above, 100 below: the view belongs at 950.
    expect(heldTop(850, 1000, 850, -50)).toBe(950);
  });
});

describe("a send while the agent is starting", () => {
  it("still counts when the prompt is the next thing to land (a warm-up had no turn)", () => {
    expect(sendSurvives(true, user())).toBe(true);
  });
  it("is dropped when a running turn's reply lands first (it queued behind that turn)", () => {
    expect(sendSurvives(true, msg())).toBe(false);
  });
  it("is not affected otherwise", () => {
    expect(sendSurvives(false, msg())).toBe(true);
  });
});

describe("promptAfter", () => {
  const item = (id: string, kind: string, midTurn = false) =>
    ({ id, ts: 0, kind, text: "t", midTurn }) as unknown as TimelineItem;
  it("sees a later prompt that starts a turn", () => {
    const items = [item("p1", "user_message"), item("r1", "agent_message"), item("p2", "user_message")];
    expect(promptAfter(items, "p1")).toBe(true);
  });
  it("ignores the reply, messages sent into the turn, and earlier prompts", () => {
    const items = [
      item("p0", "user_message"),
      item("p1", "user_message"),
      item("r1", "agent_message"),
      item("m", "user_message", true),
    ];
    expect(promptAfter(items, "p1")).toBe(false);
  });
});

describe("anchorSettled", () => {
  it("lets go once the turn is over, settled, and the reply fills the view", () => {
    expect(anchorSettled(0, 2000, 1000, 2000 + ANCHOR_SETTLE_MS)).toBe(true);
  });
  it("holds while the steps may still fold, while there is room under the prompt, or while on a turn", () => {
    expect(anchorSettled(0, 2000, 1000, 2000 + ANCHOR_SETTLE_MS - 1)).toBe(false);
    expect(anchorSettled(150, 2000, 1000, 9000)).toBe(false);
    expect(anchorSettled(0, null, 1000, 9000)).toBe(false);
  });
  it("only counts a turn that ended after the prompt was anchored", () => {
    // Off a turn since before the prompt landed (its status not in yet): not its end.
    expect(anchorSettled(0, 500, 1000, 9000)).toBe(false);
  });
});
