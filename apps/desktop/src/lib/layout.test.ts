import { describe, expect, it } from "vitest";
import {
  CHAT_MIN_WIDTH,
  clampPreviewWidth,
  PREVIEW_MIN_WIDTH,
  previewLayout,
} from "./layout";

describe("clampPreviewWidth", () => {
  it("keeps both sides at their minimum", () => {
    expect(clampPreviewWidth(100, 1000)).toBe(PREVIEW_MIN_WIDTH);
    expect(clampPreviewWidth(5000, 1000)).toBe(1000 - CHAT_MIN_WIDTH);
    expect(clampPreviewWidth(500.4, 1000)).toBe(500);
  });
  it("never goes below the preview minimum when room is short", () => {
    expect(clampPreviewWidth(500, 500)).toBe(PREVIEW_MIN_WIDTH);
  });
});

describe("previewLayout", () => {
  it("splits at the wanted width when everything fits", () => {
    expect(previewLayout(1400, 560)).toEqual({ mode: "split", width: 560 });
  });
  it("clamps the width to what the chat can spare", () => {
    expect(previewLayout(900, 800).width).toBe(900 - CHAT_MIN_WIDTH);
  });
  it("splits while chat and preview just fit, else takes the whole view", () => {
    const need = CHAT_MIN_WIDTH + PREVIEW_MIN_WIDTH;
    expect(previewLayout(need, 560)).toEqual({ mode: "split", width: PREVIEW_MIN_WIDTH });
    expect(previewLayout(need - 1, 560)).toEqual({ mode: "full", width: need - 1 });
    expect(previewLayout(600, 560)).toMatchObject({ mode: "full" });
  });
  it("does not go full before the first measurement", () => {
    expect(previewLayout(0, 560).mode).toBe("split");
  });
});
