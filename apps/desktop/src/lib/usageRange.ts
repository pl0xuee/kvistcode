import type { UsageRow } from "./types";

/** The periods the Usage view can show. "all" reads the agents' own totals; the others the usage log. */
export type UsageRange = "today" | "7d" | "30d" | "all";

export const RANGE_DAYS: Record<UsageRange, number> = { today: 1, "7d": 7, "30d": 30, all: 0 };

export const RANGE_OPTIONS: { value: UsageRange; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "7d", label: "7 days" },
  { value: "30d", label: "30 days" },
  { value: "all", label: "All" },
];

/** "All" draws at most this many days of bars. */
export const MAX_DAILY_BARS = 90;

/** Local date as the usage log keys it: "2026-12-19". */
export function dayKey(ms: number): string {
  return new Date(ms).toLocaleDateString("en-CA");
}

export interface DayTotal {
  day: string;
  usd: number;
  tokens: number;
  turns: number;
}

/**
 * One entry per day, oldest first and ending today, with empty days filled in: `days` of them, or
 * with 0 from the first logged day (at most `MAX_DAILY_BARS`).
 */
export function dailyTotals(rows: UsageRow[], days: number, now = Date.now()): DayTotal[] {
  const byDay = new Map<string, DayTotal>();
  for (const r of rows) {
    const d = byDay.get(r.day) ?? { day: r.day, usd: 0, tokens: 0, turns: 0 };
    d.usd += r.usd;
    d.tokens += r.tokens;
    d.turns += r.turns;
    byDay.set(r.day, d);
  }
  // Noon steps clear of daylight-saving jumps.
  const today = new Date(now);
  today.setHours(12, 0, 0, 0);
  let span = days;
  if (span <= 0) {
    const first = rows.reduce((min, r) => (r.day < min ? r.day : min), dayKey(now));
    const [y, m, d] = first.split("-").map(Number);
    const since = Math.round((today.getTime() - new Date(y, m - 1, d, 12).getTime()) / 86_400_000);
    span = Math.min(MAX_DAILY_BARS, Math.max(1, since + 1));
  }
  const out: DayTotal[] = [];
  for (let i = span - 1; i >= 0; i--) {
    const at = new Date(today);
    at.setDate(today.getDate() - i);
    const key = dayKey(at.getTime());
    out.push(byDay.get(key) ?? { day: key, usd: 0, tokens: 0, turns: 0 });
  }
  return out;
}

export interface RowBucket {
  key: string;
  cost: number;
  tokens: number;
  turns: number;
}

export function groupRows(rows: UsageRow[], keyOf: (r: UsageRow) => string): Map<string, RowBucket> {
  const map = new Map<string, RowBucket>();
  for (const r of rows) {
    const k = keyOf(r);
    const b = map.get(k) ?? { key: k, cost: 0, tokens: 0, turns: 0 };
    b.cost += r.usd;
    b.tokens += r.tokens;
    b.turns += r.turns;
    map.set(k, b);
  }
  return map;
}

/** The model a row is filed under; "" when the agent didn't say. */
export function modelKey(r: Pick<UsageRow, "model">): string {
  return r.model?.trim() ?? "";
}
