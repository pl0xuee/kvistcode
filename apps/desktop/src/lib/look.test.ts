import { describe, expect, it } from "vitest";
import { isLook, LOOK_KEY, LOOKS, lookOf, readLook } from "./look";

describe("lookOf (the saved look)", () => {
  it("opens a saved Classic or Minimal, or nothing saved, as Clean; keeps Terminal", () => {
    expect(lookOf("classic")).toBe("clean");
    expect(lookOf("minimal")).toBe("clean");
    expect(lookOf(null)).toBe("clean");
    expect(lookOf("clean")).toBe("clean");
    expect(lookOf("terminal")).toBe("terminal");
  });

  it("offers only Clean and Terminal in Settings", () => {
    expect(LOOKS.map((l) => l.id)).toEqual(["clean", "terminal"]);
    expect(isLook("minimal")).toBe(false);
  });
});

describe("a look saved by an older version", () => {
  it("is no longer a look of its own: Classic is gone", () => {
    expect(isLook("classic")).toBe(false);
  });

  it("reads a saved Classic from the same key as Clean, and leaves the saved value alone", () => {
    const store = new Map<string, string>([[LOOK_KEY, "classic"]]);
    const fake = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
    };
    const had = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
    Object.defineProperty(globalThis, "localStorage", { value: fake, configurable: true });
    try {
      expect(LOOK_KEY).toBe("kvistcode.look");
      expect(readLook()).toBe("clean");
      expect(store.get(LOOK_KEY)).toBe("classic");
    } finally {
      if (had) Object.defineProperty(globalThis, "localStorage", had);
      else delete (globalThis as { localStorage?: unknown }).localStorage;
    }
  });
});
