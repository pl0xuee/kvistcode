import { beforeEach, describe, expect, it } from "vitest";
import type { LineAnchor } from "../DiffView";
import { useReviewComments } from "./commentStore";

const at = (line: number): LineAnchor => ({ path: "src/a.ts", side: "new", line, code: "x", type: "add" });
const store = () => useReviewComments.getState();
const texts = (id = "a") => (store().byAgent[id] ?? []).map((c) => c.text);

describe("removing review comments once they were sent", () => {
  beforeEach(() => useReviewComments.setState({ byAgent: {} }));

  it("keeps one added while the others were on their way", () => {
    store().add("a", at(1), "first");
    store().add("a", at(2), "second");
    const sent = store().byAgent.a;
    store().add("a", at(3), "written meanwhile");
    store().removeSent("a", sent);
    expect(texts()).toEqual(["written meanwhile"]);
  });

  it("keeps a sent one whose text was changed meanwhile, and drops the rest", () => {
    store().add("a", at(1), "first");
    store().add("a", at(2), "second");
    const sent = store().byAgent.a;
    store().update("a", sent[0].id, "first, reworded");
    store().removeSent("a", sent);
    expect(texts()).toEqual(["first, reworded"]);
  });

  it("leaves other agents' comments alone", () => {
    store().add("a", at(1), "mine");
    store().add("b", at(1), "theirs");
    store().removeSent("a", store().byAgent.a);
    expect(texts()).toEqual([]);
    expect(texts("b")).toEqual(["theirs"]);
  });
});
