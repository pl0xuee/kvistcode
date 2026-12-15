import { afterEach, describe, expect, it } from "vitest";
import { nextRun, scheduleClockShift, scheduleNow, serverOffsetMinutes, untilLabel } from "./schedules";
import { setServerTimeZone } from "./utils";

const WINTER = Date.UTC(2026, 0, 15, 12, 0);
const SUMMER = Date.UTC(2026, 6, 15, 12, 0);

describe("the server's UTC offset", () => {
  it("follows the zone's daylight saving when the browser knows the name", () => {
    expect(serverOffsetMinutes("Europe/Oslo, UTC+01:00", WINTER)).toBe(60);
    expect(serverOffsetMinutes("Europe/Oslo, UTC+01:00", SUMMER)).toBe(120);
    expect(serverOffsetMinutes("UTC, UTC+00:00", SUMMER)).toBe(0);
  });

  it("falls back to the reported offset", () => {
    expect(serverOffsetMinutes("UTC-05:30", WINTER)).toBe(-330);
    expect(serverOffsetMinutes("Not/AZone, UTC+03:00", WINTER)).toBe(180);
    expect(serverOffsetMinutes("something odd", WINTER)).toBeNull();
  });
});

describe("the clock schedules run on", () => {
  afterEach(() => setServerTimeZone(null));

  it("is the browser's own clock in the app", () => {
    expect(scheduleClockShift(null, WINTER)).toBe(0);
    expect(scheduleNow(WINTER)).toBe(WINTER);
  });

  it("is the server's wall clock in a browser", () => {
    const local = -new Date(WINTER).getTimezoneOffset();
    expect(scheduleClockShift("UTC+00:00", WINTER)).toBe(-local * 60_000);
    expect(scheduleClockShift("something odd", WINTER)).toBe(0);
    setServerTimeZone("Asia/Tokyo, UTC+09:00");
    const clock = new Date(scheduleNow(WINTER));
    // 12:00 UTC is 21:00 in Tokyo, whatever zone this test runs in.
    expect([clock.getHours(), clock.getMinutes()]).toEqual([21, 0]);
  });

  it("counts down to the server's time, not the browser's", () => {
    setServerTimeZone("Asia/Tokyo, UTC+09:00");
    const clock = scheduleNow(WINTER);
    // 21:00 in Tokyo now; a 22:30 schedule there is 1h 30m away for everyone.
    const next = nextRun({ time: "22:30", days: [] }, new Date(clock));
    expect(next && untilLabel(next, clock)).toBe("in 1h 30m");
  });
});
