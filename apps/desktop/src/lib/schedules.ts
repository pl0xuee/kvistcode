// Pure helpers for schedules: next-run computation (local time) and human summaries.
import type { Schedule } from "./types";
import { getServerTimeZone, getServerTimeZoneAt } from "./utils";

/** Minutes east of UTC for "+01:00"-style parts, or null. */
function offsetMinutes(sign: string, hh: string, mm: string): number {
  return (sign === "-" ? -1 : 1) * (Number(hh) * 60 + Number(mm));
}

/** UTC offset in minutes of an IANA zone at `at`, or null when the browser doesn't know the name. */
function zoneOffsetMinutes(zone: string, at: number): number | null {
  try {
    const name = new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "longOffset" })
      .formatToParts(at)
      .find((p) => p.type === "timeZoneName")?.value;
    const m = name ? /^GMT(?:([+-])(\d{2}):(\d{2}))?$/.exec(name) : null;
    if (m) return m[1] ? offsetMinutes(m[1], m[2], m[3]) : 0;
  } catch {
    // Unknown zone name.
  }
  return null;
}

/**
 * The server's UTC offset in minutes at `at`, from what its session reports ("Europe/Oslo, UTC+01:00"
 * or just "UTC+01:00"): the zone's name when this browser knows it AND it agrees with the reported
 * offset (a stale `/etc/timezone` can report e.g. "Etc/UTC, UTC+01:00" while schedules run on
 * `/etc/localtime`), else the offset it reported. Null when it can't tell.
 */
export function serverOffsetMinutes(
  serverTimeZone: string,
  at: number,
  reportedAt?: number,
): number | null {
  const m = /UTC([+-])(\d{2}):(\d{2})\s*$/.exec(serverTimeZone);
  const reported = m ? offsetMinutes(m[1], m[2], m[3]) : null;
  const parts = serverTimeZone.split(",").map((p) => p.trim());
  if (parts.length > 1) {
    const zoneAt = zoneOffsetMinutes(parts[0], at);
    if (zoneAt !== null) {
      if (reported === null) return zoneAt;
      if (reportedAt !== undefined) {
        if (zoneOffsetMinutes(parts[0], reportedAt) === reported) return zoneAt;
      } else {
        const y = new Date(at).getUTCFullYear();
        if (
          zoneAt === reported ||
          zoneOffsetMinutes(parts[0], Date.UTC(y, 0, 15, 12)) === reported ||
          zoneOffsetMinutes(parts[0], Date.UTC(y, 6, 15, 12)) === reported
        ) {
          return zoneAt;
        }
      }
    }
  }
  return reported;
}

/**
 * Milliseconds to add to this browser's clock to read the wall time schedules run by. On
 * kvistcode-server they run by the server's clock, which may be in another time zone than the
 * browser; in the app (no server time zone) it is 0.
 */
export function scheduleClockShift(
  serverTimeZone: string | null,
  at: number = Date.now(),
  reportedAt?: number,
): number {
  if (!serverTimeZone) return 0;
  const server = serverOffsetMinutes(serverTimeZone, at, reportedAt);
  if (server === null) return 0;
  const local = -new Date(at).getTimezoneOffset();
  return (server - local) * 60_000;
}

/**
 * `now` moved so its local wall time is the one schedules run by: pass it to nextRun and whenLabel
 * together (use `untilSchedule` for countdowns so daylight-saving changes in either zone stay exact).
 */
export function scheduleNow(now: number = Date.now()): number {
  return now + scheduleClockShift(getServerTimeZone(), now, getServerTimeZoneAt());
}

/** Countdown from real `now` to `when` (a Date on `scheduleNow`'s wall clock), right across DST changes. */
export function untilSchedule(when: Date, now: number = Date.now()): string {
  const tz = getServerTimeZone();
  if (!tz) return untilLabel(when, now);
  const at = getServerTimeZoneAt();
  const off0 = serverOffsetMinutes(tz, now, at);
  if (off0 === null) return untilLabel(when, now);
  const wallUtc = Date.UTC(
    when.getFullYear(),
    when.getMonth(),
    when.getDate(),
    when.getHours(),
    when.getMinutes(),
    when.getSeconds(),
    when.getMilliseconds(),
  );
  const approx = wallUtc - off0 * 60_000;
  const off1 = serverOffsetMinutes(tz, approx, at) ?? off0;
  return untilLabel(new Date(wallUtc - off1 * 60_000), now);
}

export const DAY_SHORT = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] as const;
export const DAY_LONG = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"] as const;
export const WEEKDAYS = [1, 2, 3, 4, 5];

/** "HH:MM" -> [hours, minutes], or null when malformed. */
export function parseTime(time: string): [number, number] | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(time.trim());
  if (!m) return null;
  const h = Number(m[1]);
  const min = Number(m[2]);
  if (h > 23 || min > 59) return null;
  return [h, min];
}

/** Normalized day set: [] and all-seven both mean "every day". */
export function normalizeDays(days: number[]): number[] {
  const set = [...new Set(days.filter((d) => d >= 0 && d <= 6))].sort((a, b) => a - b);
  return set.length === 7 ? [] : set;
}

export function runsOn(days: number[], day: number): boolean {
  return days.length === 0 || days.includes(day);
}

/** Next local time strictly after `from` that matches the schedule, or null if the time is invalid. */
export function nextRun(
  s: Pick<Schedule, "time" | "days"> & Pick<Partial<Schedule>, "everyHours">,
  from: Date = new Date(),
): Date | null {
  const t = parseTime(s.time);
  if (!t) return null;
  // `time`, then every `everyHours` until the day ends (as the core runs it).
  const step = s.everyHours && s.everyHours >= 1 && s.everyHours <= 23 ? s.everyHours : 24;
  for (let i = 0; i <= 7; i++) {
    for (let h = t[0]; h < 24; h += step) {
      const c = new Date(from.getFullYear(), from.getMonth(), from.getDate() + i, h, t[1], 0, 0);
      if (c.getTime() > from.getTime() && runsOn(s.days, c.getDay())) return c;
    }
  }
  return null;
}

/** Locale clock for "HH:MM", e.g. "8:30 AM" or "08:30". */
export function formatClock(time: string): string {
  const t = parseTime(time);
  if (!t) return time;
  return new Date(2000, 0, 1, t[0], t[1]).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
}

/** The "Repeat" choices offered for a schedule, in hours (any 1-23 is valid). */
export const REPEAT_HOURS = [1, 2, 3, 4, 6, 8, 12];

/** "Once a day", "Every hour", "Every 3 hours". */
export function repeatLabel(everyHours: number | null | undefined): string {
  if (!everyHours) return "Once a day";
  return everyHours === 1 ? "Every hour" : `Every ${everyHours} hours`;
}

/**
 * "Every day at 2:00 AM", "Weekdays at 8:30 AM", "Mon, Wed at 9:00 AM"; repeating ones say so:
 * "Weekdays, every 2 hours from 8:30 AM", "Every hour from 9:00 AM".
 */
export function scheduleSummary(s: Pick<Schedule, "time" | "days"> & Pick<Partial<Schedule>, "everyHours">): string {
  const days = normalizeDays(s.days);
  const clock = formatClock(s.time);
  const repeats = !!s.everyHours && s.everyHours >= 1 && s.everyHours <= 23;
  const at = repeats ? `${repeatLabel(s.everyHours).toLowerCase()} from ${clock}` : `at ${clock}`;
  let when: string | null;
  const key = days.join(",");
  if (days.length === 0) when = repeats ? null : "Every day";
  else if (key === "1,2,3,4,5") when = "Weekdays";
  else if (key === "0,6") when = "Weekends";
  else if (days.length === 1) when = `${DAY_LONG[days[0]]}s`;
  // Week starts Monday for display.
  else when = [...days].sort((a, b) => ((a + 6) % 7) - ((b + 6) % 7)).map((d) => DAY_SHORT[d]).join(", ");
  if (!when) return at.charAt(0).toUpperCase() + at.slice(1);
  return repeats ? `${when}, ${at}` : `${when} ${at}`;
}

/** "in 45s", "in 12m", "in 3h 12m", "in 2d 4h". */
export function untilLabel(when: Date, now: number = Date.now()): string {
  const s = Math.max(0, Math.round((when.getTime() - now) / 1000));
  if (s < 60) return "in less than a minute";
  const m = Math.floor(s / 60);
  if (m < 60) return `in ${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return m % 60 ? `in ${h}h ${m % 60}m` : `in ${h}h`;
  const d = Math.floor(h / 24);
  return h % 24 ? `in ${d}d ${h % 24}h` : `in ${d}d`;
}

/** "Today 2:00 AM", "Tomorrow 8:30 AM", "Tue 9:00 AM". */
export function whenLabel(when: Date, now: number = Date.now()): string {
  const today = new Date(now);
  const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const dayDiff = Math.round((startOf(when) - startOf(today)) / 86_400_000);
  const clock = when.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  if (dayDiff === 0) return `Today ${clock}`;
  if (dayDiff === 1) return `Tomorrow ${clock}`;
  return `${DAY_SHORT[when.getDay()]} ${clock}`;
}

/** Sort: enabled first by next run, then disabled by name. */
export function sortSchedules(list: Schedule[], now: Date = new Date()): Schedule[] {
  const key = (s: Schedule) => (s.enabled ? (nextRun(s, now)?.getTime() ?? Number.MAX_SAFE_INTEGER) : Infinity);
  return [...list].sort((a, b) => key(a) - key(b) || a.name.localeCompare(b.name));
}
