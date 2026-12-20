import { afterEach, describe, expect, it } from "vitest";
import { appendToDraft, draftKey, joinDraft, onDraftAppend } from "./drafts";
import { storage } from "./storage";

afterEach(() => storage.remove(draftKey("a-append")));

describe("appendToDraft", () => {
  it("adds to the saved draft on the same line when no message box is open", () => {
    appendToDraft("a-append", "src/api.ts:42");
    expect(storage.get(draftKey("a-append"))).toBe("src/api.ts:42");
    appendToDraft("a-append", "src/b.ts:7");
    expect(storage.get(draftKey("a-append"))).toBe("src/api.ts:42 src/b.ts:7");
  });
  it("goes to the open message box instead, until it closes", () => {
    const got: string[] = [];
    const off = onDraftAppend("a-append", (t) => got.push(t));
    appendToDraft("a-append", "x.ts:1");
    expect(got).toEqual(["x.ts:1"]);
    expect(storage.get(draftKey("a-append"))).toBeNull();
    off();
    appendToDraft("a-append", "y.ts:2");
    expect(got).toEqual(["x.ts:1"]);
    expect(storage.get(draftKey("a-append"))).toBe("y.ts:2");
  });
  it("joins without doubling spaces", () => {
    expect(joinDraft("", "a:1")).toBe("a:1");
    expect(joinDraft("look at  \n", "a:1")).toBe("look at a:1");
  });
});
