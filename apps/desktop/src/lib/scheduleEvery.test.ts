import { describe, expect, it } from "vitest";
import { nextRun } from "./schedules";

describe("a schedule that repeats every few hours", () => {
  // 2026-10-26 is a Monday.
  const at = (d: number, h: number, m = 0) => new Date(2026, 9, d, h, m);

  it("runs at the time, then every N hours until midnight", () => {
    const s = { time: "09:30", days: [1], everyHours: 4 };
    expect(nextRun(s, at(26, 8))).toEqual(at(26, 9, 30));
    expect(nextRun(s, at(26, 9, 30))).toEqual(at(26, 13, 30));
    expect(nextRun(s, at(26, 18))).toEqual(at(26, 21, 30));
    // After the last one of the day, the next chosen day starts over at the time.
    expect(nextRun(s, at(26, 22))).toEqual(new Date(2026, 10, 2, 9, 30));
  });

  it("runs once a day without it", () => {
    expect(nextRun({ time: "09:30", days: [], everyHours: null }, at(26, 10))).toEqual(at(27, 9, 30));
  });
});
