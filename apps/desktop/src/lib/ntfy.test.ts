import { describe, expect, it } from "vitest";
import { MASKED, ntfyUrlValid } from "./ntfy";

describe("ntfyUrlValid", () => {
  it("takes the saved URL as a browser gets it (masked)", () => {
    expect(ntfyUrlValid(MASKED)).toBe(true);
    expect(ntfyUrlValid(` ${MASKED} `)).toBe(true);
  });

  it("takes an empty field and full http(s) URLs", () => {
    expect(ntfyUrlValid("")).toBe(true);
    expect(ntfyUrlValid("https://ntfy.sh/kvistcode-7f3k2")).toBe(true);
    expect(ntfyUrlValid("http://ntfy.local/topic")).toBe(true);
  });

  it("refuses anything else", () => {
    expect(ntfyUrlValid("ntfy.sh/topic")).toBe(false);
    expect(ntfyUrlValid(`${MASKED}x`)).toBe(false);
    expect(ntfyUrlValid("•••")).toBe(false);
  });
});
