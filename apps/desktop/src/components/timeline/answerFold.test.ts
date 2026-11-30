import { describe, expect, it } from "vitest";
import {
  ANSWER_FOLD_LINES,
  ANSWER_PREVIEW_LINES,
  answerCanFold,
  foldedAwayLines,
  foldedHeightPx,
  isAnswerFolded,
  setAnswerFolded,
} from "./answerFold";

describe("folding a long answer by hand", () => {
  it("is offered only past the line limit and a little slack", () => {
    expect(answerCanFold(ANSWER_FOLD_LINES * 24, 24)).toBe(false);
    expect(answerCanFold((ANSWER_FOLD_LINES + 2) * 24, 24)).toBe(false);
    expect(answerCanFold((ANSWER_FOLD_LINES + 2) * 24 + 1, 24)).toBe(true);
    expect(answerCanFold(10_000, 0)).toBe(false);
  });

  it("keeps the first lines and counts what it hides", () => {
    expect(foldedHeightPx(24)).toBe(ANSWER_PREVIEW_LINES * 24);
    expect(foldedAwayLines(40 * 24, 24)).toBe(40 - ANSWER_PREVIEW_LINES);
    expect(foldedAwayLines(100, 24)).toBe(0);
    expect(foldedAwayLines(100, 0)).toBe(0);
  });

  it("remembers folds by message, so they outlive a remount", () => {
    expect(isAnswerFolded("m-1")).toBe(false);
    setAnswerFolded("m-1", true);
    setAnswerFolded("m-1", true);
    expect(isAnswerFolded("m-1")).toBe(true);
    expect(isAnswerFolded("m-2")).toBe(false);
    setAnswerFolded("m-1", false);
    expect(isAnswerFolded("m-1")).toBe(false);
  });

  it("forgets the oldest folds in a very long session", () => {
    for (let i = 0; i < 501; i++) setAnswerFolded(`old-${i}`, true);
    expect(isAnswerFolded("old-0")).toBe(false);
    expect(isAnswerFolded("old-1")).toBe(true);
    expect(isAnswerFolded("old-500")).toBe(true);
    for (let i = 0; i < 501; i++) setAnswerFolded(`old-${i}`, false);
  });
});
