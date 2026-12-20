import { afterEach, describe, expect, it } from "vitest";
import { SERVER_WORDING, forgetHost, hw, isHeadless, setHeadless } from "./host";

describe("headless wording", () => {
  afterEach(() => forgetHost());

  it("leaves the desktop wording alone", () => {
    expect(isHeadless()).toBe(false);
    expect(hw("Add one in Kvistcode on your computer.")).toBe("Add one in Kvistcode on your computer.");
  });

  it("words pointers for a server", () => {
    setHeadless(true);
    expect(isHeadless()).toBe(true);
    expect(hw("Add one in Kvistcode on your computer.")).toBe("Add one on the server.");
    expect(hw("Start one from here with New agent, or in Kvistcode on your computer.")).toBe("Start one from here with New agent.");
    expect(hw("Pair a different computer")).toBe("Pair a different server");
  });

  it("is remembered between visits and forgotten on unpair", () => {
    setHeadless(true);
    expect(localStorage.getItem("armada.headless")).toBe("1");
    forgetHost();
    expect(localStorage.getItem("armada.headless")).toBeNull();
    expect(isHeadless()).toBe(false);
  });
});

describe("server wording table", () => {
  // Every source file but the table itself: a pattern that matches none of them is stale.
  const sources = Object.entries(import.meta.glob(["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!./host.ts"], { query: "?raw", import: "default", eager: true }) as Record<string, string>);

  it("reads the app's sources", () => {
    expect(sources.length).toBeGreaterThan(50);
  });

  it.each(SERVER_WORDING.map(([pattern]) => [pattern.source, pattern] as const))("still finds %s", (_, pattern) => {
    expect(sources.some(([, text]) => new RegExp(pattern.source).test(text))).toBe(true);
  });

  it("points at things a browser can do, not repo files or logs", () => {
    for (const [, to] of SERVER_WORDING) expect(to).not.toMatch(/docs\/|\.md\b|its log/);
  });
});
