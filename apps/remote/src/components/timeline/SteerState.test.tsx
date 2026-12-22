import { describe, expect, it, vi } from "vitest";
import { renderToString } from "@/test/render";
import type { TimelineItem } from "@/lib/types";

vi.mock("react", async (importOriginal) => {
  const m = await importOriginal<typeof import("react")>();
  return { ...m, memo: (c: unknown) => c, useState: (v: unknown) => [v, () => {}], useRef: (v: unknown) => ({ current: v }), useEffect: () => {} };
});
vi.mock("../Markdown", () => ({ Markdown: ({ text }: { text: string }) => <div data-md={text} /> }));
vi.mock("../Images", () => ({ ImageStrip: () => null }));
vi.mock("../LocalImage", () => ({ LocalImage: () => null }));
vi.mock("../CopyButton", () => ({ CopyButton: () => null }));
vi.mock("../MessageFold", () => ({ MessageFold: ({ children }: { children: unknown }) => children }));
vi.mock("../Icon", () => ({ Icon: () => null, Spinner: () => null }));
vi.mock("@/lib/dev", () => ({ devParam: () => null }));
vi.mock("./DiffView", () => ({ DiffList: () => null }));

const { UserBubble, NoticeRow } = await import("./Items");

type Notice = Extract<TimelineItem, { kind: "notice" }>;
const notice = (resend?: string): Notice => ({
  id: "n",
  agentId: "a",
  seq: 2,
  ts: 1,
  kind: "notice",
  level: "warn",
  text: "Your message wasn't read before the turn stopped: “hi”",
  resend,
});

describe("a message sent while the agent works", () => {
  it("says it is waiting to be read until the agent read it", () => {
    expect(renderToString(<UserBubble text="hi" ts={1} midTurn steer="pending" />)).toContain("Waiting to be read");
    const read = renderToString(<UserBubble text="hi" ts={1} midTurn steer="read" />);
    expect(read).toContain("Sent while it was working");
    expect(read).not.toContain("Waiting");
  });

  it("says when it wasn't delivered, or went back to the queue", () => {
    expect(renderToString(<UserBubble text="hi" ts={1} midTurn steer="notDelivered" />)).toContain("Not delivered");
    expect(renderToString(<UserBubble text="hi" ts={1} midTurn steer="requeued" />)).toContain("moved to the queue");
    expect(renderToString(<UserBubble text="hi" ts={1} midTurn steer="resent" />)).toContain("sent again");
  });

  it("keeps the old wording for messages from older versions", () => {
    expect(renderToString(<UserBubble text="hi" ts={1} midTurn awaiting />)).toContain("read at its next step");
  });

  it("offers Resend on the notice only while it applies", () => {
    expect(renderToString(<NoticeRow item={notice("m1")} onResend={() => {}} />)).toContain("Resend");
    expect(renderToString(<NoticeRow item={notice("m1")} />)).not.toContain("Resend");
    expect(renderToString(<NoticeRow item={notice()} onResend={() => {}} />)).not.toContain("Resend");
  });
});
