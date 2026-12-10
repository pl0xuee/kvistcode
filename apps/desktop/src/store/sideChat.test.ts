// The /btw command's reply (a running entry) can reach the browser after the event stream already
// delivered the finished answer; the answer must stay.
import { describe, expect, it } from "vitest";
import type { SideChatEntry } from "@/lib/types";
import { useSideChat } from "./sideChat";

const entry = (over: Partial<SideChatEntry>): SideChatEntry => ({
  id: "e1",
  agentId: "a1",
  question: "what is this project?",
  answer: "",
  status: "running",
  error: null,
  createdAt: 1,
  finishedAt: null,
  ...over,
});

describe("side chat store", () => {
  it("keeps a finished answer when the older running reply arrives late", () => {
    useSideChat.getState().upsert(entry({ status: "done", answer: "A notes app.", finishedAt: 2 }));
    useSideChat.getState().upsert(entry({}));
    expect(useSideChat.getState().byAgent.a1).toEqual([entry({ status: "done", answer: "A notes app.", finishedAt: 2 })]);
  });

  it("keeps streamed text over an older running copy, and still takes newer ones", () => {
    useSideChat.getState().clear("a2");
    useSideChat.getState().upsert(entry({ agentId: "a2", answer: "A notes" }));
    useSideChat.getState().upsert(entry({ agentId: "a2" }));
    expect(useSideChat.getState().byAgent.a2?.[0].answer).toBe("A notes");
    useSideChat.getState().upsert(entry({ agentId: "a2", answer: "A notes app" }));
    useSideChat.getState().upsert(entry({ agentId: "a2", status: "error", error: "timed out" }));
    expect(useSideChat.getState().byAgent.a2?.[0].status).toBe("error");
  });
});
