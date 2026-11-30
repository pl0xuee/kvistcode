import { beforeEach, describe, expect, it } from "vitest";
import {
  attachmentSizeKey,
  fileSizeKey,
  GUESSED_SIZE,
  knownSize,
  markdownPictureCount,
  pictureBox,
  picturesHeight,
  rememberSize,
  resetPictureSizesForTests,
  storedSizeKey,
} from "./pictureSize";

beforeEach(() => resetPictureSizesForTests());

describe("picture sizes", () => {
  it("keys a stored picture by its file and an inline one by its bytes", () => {
    expect(attachmentSizeKey({ name: "a.png", mimeType: "image/png", path: "ab12.png" })).toBe(storedSizeKey("ab12.png"));
    const a = attachmentSizeKey({ name: "a.png", mimeType: "image/png", data: "x".repeat(100) + "A" });
    const b = attachmentSizeKey({ name: "a.png", mimeType: "image/png", data: "x".repeat(100) + "B" });
    expect(a).not.toBe(b);
    expect(attachmentSizeKey({ name: "a.png", mimeType: "image/png" })).toBeUndefined();
    expect(fileSizeKey("a1", "shot.png")).not.toBe(fileSizeKey("a2", "shot.png"));
  });

  it("remembers only real sizes", () => {
    rememberSize("k", 0, 10);
    rememberSize("k", Number.NaN, 10);
    rememberSize(undefined, 10, 10);
    expect(knownSize("k")).toBeUndefined();
    rememberSize("k", 960, 600);
    expect(knownSize("k")).toEqual({ w: 960, h: 600 });
    expect(knownSize(undefined)).toBeUndefined();
  });

  it("forgets the oldest sizes past its limit", () => {
    for (let i = 0; i <= 2000; i++) rememberSize(`k${i}`, 10, 10);
    expect(knownSize("k0")).toBeUndefined();
    expect(knownSize("k1")).toEqual({ w: 10, h: 10 });
    expect(knownSize("k2000")).toEqual({ w: 10, h: 10 });
  });

  it("reserves the box the picture will have, at most so tall and never wider than its column", () => {
    expect(pictureBox(undefined, 320)).toBeUndefined();
    // A wide screenshot: as tall as allowed.
    expect(pictureBox({ w: 1920, h: 1200 }, 320)).toEqual({
      width: "512px",
      maxWidth: "100%",
      height: "auto",
      aspectRatio: "1920 / 1200",
    });
    // A small picture keeps its own size.
    expect(pictureBox({ w: 120, h: 80 }, 320)?.width).toBe("120px");
    // A tall one is narrowed to the height limit.
    expect(pictureBox({ w: 300, h: 900 }, 300)?.width).toBe("100px");
  });

  it("guesses a row of pictures' height from what it knows", () => {
    expect(picturesHeight(undefined, 420)).toBe(0);
    const shot = { name: "s.png", mimeType: "image/png", path: "s.png" };
    expect(picturesHeight([shot], 420)).toBe(Math.min(420, GUESSED_SIZE.h));
    rememberSize(storedSizeKey("s.png"), 200, 100);
    expect(picturesHeight([shot], 420)).toBe(100);
  });

  it("counts markdown pictures, not links", () => {
    expect(markdownPictureCount("no pictures, a [link](x.png)")).toBe(0);
    expect(markdownPictureCount("![a](one.png) and ![](two.png)\n![b](three.png)")).toBe(3);
  });
});
