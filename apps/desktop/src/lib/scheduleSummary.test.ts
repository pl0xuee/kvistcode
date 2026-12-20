import { describe, expect, it } from "vitest";
import { formatClock, repeatLabel, scheduleSummary } from "./schedules";

describe("scheduleSummary", () => {
  const nine = formatClock("09:00");

  it("says the days and the time", () => {
    expect(scheduleSummary({ time: "09:00", days: [] })).toBe(`Every day at ${nine}`);
    expect(scheduleSummary({ time: "09:00", days: [1, 2, 3, 4, 5] })).toBe(`Weekdays at ${nine}`);
    expect(scheduleSummary({ time: "09:00", days: [3, 1] })).toBe(`Mon, Wed at ${nine}`);
  });

  it("says how often a repeating schedule runs", () => {
    expect(scheduleSummary({ time: "09:00", days: [], everyHours: 1 })).toBe(`Every hour from ${nine}`);
    expect(scheduleSummary({ time: "09:00", days: [1, 2, 3, 4, 5], everyHours: 2 })).toBe(
      `Weekdays, every 2 hours from ${nine}`,
    );
    expect(scheduleSummary({ time: "09:00", days: [2], everyHours: 6 })).toBe(`Tuesdays, every 6 hours from ${nine}`);
  });

  it("ignores a repeat out of range", () => {
    expect(scheduleSummary({ time: "09:00", days: [], everyHours: 30 })).toBe(`Every day at ${nine}`);
  });
});

describe("repeatLabel", () => {
  it("names the cadence", () => {
    expect(repeatLabel(null)).toBe("Once a day");
    expect(repeatLabel(1)).toBe("Every hour");
    expect(repeatLabel(4)).toBe("Every 4 hours");
  });
});
