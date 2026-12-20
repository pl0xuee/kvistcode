import { describe, expect, it } from "vitest";
import { dailyTotals, dayKey, groupRows, MAX_DAILY_BARS, modelKey } from "./usageRange";
import type { UsageRow } from "./types";

const now = new Date(2026, 11, 19, 15).getTime();
const row = (day: string, usd: number, model: string | null = "Opus"): UsageRow => ({
  day,
  provider: "claude",
  accountId: "acc",
  projectPath: "/p",
  model,
  usd,
  tokens: usd * 1000,
  turns: 1,
  deleted: false,
});

describe("usage range", () => {
  it("fills empty days and ends today", () => {
    const days = dailyTotals([row("2026-12-17", 2), row("2026-12-17", 1), row("2026-12-19", 4)], 7, now);
    expect(days).toHaveLength(7);
    expect(days[6]).toMatchObject({ day: "2026-12-19", usd: 4 });
    expect(days[4]).toMatchObject({ day: "2026-12-17", usd: 3, tokens: 3000, turns: 2 });
    expect(days[5].usd).toBe(0);
    expect(days[0].day).toBe("2026-12-13");
  });

  it("starts All at the first logged day, within the cap", () => {
    expect(dailyTotals([row("2026-12-10", 1)], 0, now)).toHaveLength(10);
    expect(dailyTotals([], 0, now)).toHaveLength(1);
    expect(dailyTotals([row("2025-01-01", 1)], 0, now)).toHaveLength(MAX_DAILY_BARS);
  });

  it("crosses a month and a daylight-saving change one day at a time", () => {
    const march = new Date(2026, 2, 31, 9).getTime();
    const days = dailyTotals([], 40, march).map((d) => d.day);
    expect(new Set(days).size).toBe(40);
    expect(days[39]).toBe(dayKey(march));
    expect(days[39 - 31]).toBe("2026-02-28");
  });

  it("groups rows and files unknown models together", () => {
    const by = groupRows([row("2026-12-19", 1), row("2026-12-18", 2), row("2026-12-18", 5, " ")], modelKey);
    expect(by.get("Opus")).toMatchObject({ cost: 3, turns: 2 });
    expect(by.get("")?.cost).toBe(5);
  });
});
