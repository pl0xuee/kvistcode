import { describe, expect, it } from "vitest";
import { oneAtATime } from "./local";

const later = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe("oneAtATime", () => {
  it("starts each save only after the one before it, even when an earlier one is slower", async () => {
    const inOrder = oneAtATime();
    const log: string[] = [];
    const save = (name: string, ms: number) =>
      inOrder(async () => {
        log.push(`start ${name}`);
        await later(ms);
        log.push(`end ${name}`);
        return name;
      });
    const results = await Promise.all([save("a", 30), save("b", 1), save("c", 10)]);
    expect(results).toEqual(["a", "b", "c"]);
    expect(log).toEqual(["start a", "end a", "start b", "end b", "start c", "end c"]);
  });

  it("a failed save doesn't stop the next one", async () => {
    const inOrder = oneAtATime();
    const failed = inOrder(async () => {
      throw new Error("disk full");
    });
    const next = inOrder(async () => "saved");
    await expect(failed).rejects.toThrow("disk full");
    await expect(next).resolves.toBe("saved");
  });
});
