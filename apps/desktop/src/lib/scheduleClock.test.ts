import { afterEach, describe, expect, it } from "vitest";
import { nextRun, scheduleClockShift, scheduleNow, serverOffsetMinutes, untilLabel, untilSchedule } from "./schedules";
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

  it("ignores a stale zone name that disagrees with the server's reported offset", () => {
    // e.g. stale /etc/timezone ("Etc/UTC") while /etc/localtime is UTC+01:00.
    expect(serverOffsetMinutes("Etc/UTC, UTC+01:00", WINTER)).toBe(60);
    expect(serverOffsetMinutes("Etc/UTC, UTC+01:00", WINTER, WINTER)).toBe(60);
    // London is UTC+00:00 in winter; if the server reports UTC+01:00 in winter, the name is stale.
    expect(serverOffsetMinutes("Europe/London, UTC+01:00", WINTER, WINTER)).toBe(60);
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
    expect(next && untilSchedule(next, WINTER)).toBe("in 1h 30m");
  });

  it("counts down accurately across the server's daylight-saving change", () => {
    // Oslo springs forward on 2026-03-29 at 02:00 (+01:00 -> +02:00).
    const before = Date.UTC(2026, 2, 28, 12, 0); // 13:00 in Oslo
    setServerTimeZone("Europe/Oslo, UTC+01:00", before);
    const clock = scheduleNow(before);
    const next = nextRun({ time: "13:00", days: [] }, new Date(clock));
    // 13:00 tomorrow in Oslo is 11:00 UTC: 23 real hours later, not 24.
    expect(next && untilSchedule(next, before)).toBe("in 23h");
  });
});
