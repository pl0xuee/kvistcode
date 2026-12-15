// A /btw answer closed while it was still coming in stays closed when more of it arrives.
import { describe, expect, it } from "vitest";
import type { SideChatEntry } from "@/lib/types";
import { useSideChat } from "./sideChat";

const entry = (over: Partial<SideChatEntry>): SideChatEntry => ({
  id: "d1",
  agentId: "a9",
  question: "why?",
  answer: "",
  status: "running",
  error: null,
  createdAt: 1,
  finishedAt: null,
  ...over,
});

describe("closing a /btw answer", () => {
  it("stays closed when more text streams in", () => {
    const s = useSideChat.getState();
    s.upsert(entry({ answer: "Because" }));
    s.dismiss("a9", "d1");
    s.upsert(entry({ answer: "Because it is" }));
    s.upsert(entry({ status: "done", answer: "Because it is.", finishedAt: 2 }));
    expect(useSideChat.getState().byAgent.a9).toBeUndefined();
  });

  it("stays cleared, and a new question still shows", () => {
    const s = useSideChat.getState();
    s.upsert(entry({ id: "d2", agentId: "a8" }));
    s.clear("a8");
    s.upsert(entry({ id: "d2", agentId: "a8", answer: "late" }));
    expect(useSideChat.getState().byAgent.a8).toBeUndefined();
    s.upsert(entry({ id: "d3", agentId: "a8" }));
    expect(useSideChat.getState().byAgent.a8?.map((e) => e.id)).toEqual(["d3"]);
  });
});
