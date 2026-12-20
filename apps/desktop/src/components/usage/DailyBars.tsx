import { Tooltip } from "@/components/ui/tooltip";
import { formatCost, formatTokens } from "@/lib/format";
import type { DayTotal } from "@/lib/usageRange";

const dayLabel = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const longDay = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });

function dateOf(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d, 12);
}

/**
 * Spend (or tokens) per day as thin columns on one baseline. The whole column height is the hover
 * target; a hidden table carries the same numbers for screen readers.
 */
export function DailyBars({ days, metric }: { days: DayTotal[]; metric: "cost" | "tokens" }) {
  const value = (d: DayTotal) => (metric === "cost" ? d.usd : d.tokens);
  const show = (n: number) => (metric === "cost" ? formatCost(n) : formatTokens(n));
  const max = Math.max(0, ...days.map(value));
  const total = days.reduce((s, d) => s + value(d), 0);
  const active = days.filter((d) => value(d) > 0).length;
  if (max === 0) {
    return (
      <div className="py-8 text-center text-small text-steel">
        {metric === "cost" ? "Nothing spent in this period" : "No tokens used in this period"}
      </div>
    );
  }
  // Labels under the first, middle and last column; more would collide on 30+ days.
  const ticks = new Set([0, Math.floor((days.length - 1) / 2), days.length - 1]);
  return (
    <figure>
      <div className="mb-2 flex items-baseline justify-between gap-3 text-meta text-steel tabular">
        <span>
          <span className="text-small font-medium text-fg">{show(total)}</span> over {days.length}{" "}
          {days.length === 1 ? "day" : "days"}
        </span>
        <span>
          {show(total / Math.max(1, active))} a day when used · peak {show(max)}
        </span>
      </div>
      <div className="relative h-[120px] border-b border-line" aria-hidden>
        <div className="absolute inset-x-0 top-0 border-t border-dashed border-line/60" />
        <div className="absolute inset-0 flex items-stretch gap-[2px]">
          {days.map((d) => {
            const v = value(d);
            return (
              <Tooltip
                key={d.day}
                content={
                  <div className="space-y-0.5 py-0.5 tabular">
                    <div className="font-medium">{longDay.format(dateOf(d.day))}</div>
                    <div className="text-muted">
                      {formatCost(d.usd)} · {formatTokens(d.tokens)} tokens · {d.turns}{" "}
                      {d.turns === 1 ? "turn" : "turns"}
                    </div>
                  </div>
                }
              >
                <div className="group/day flex min-w-0 flex-1 items-end rounded-t-[4px] hover:bg-raised/40">
                  <div
                    className="w-full rounded-t-[4px] bg-accent/80 transition-colors group-hover/day:bg-accent"
                    style={{ height: v > 0 ? `max(2px, ${(v / max) * 100}%)` : 0 }}
                  />
                </div>
              </Tooltip>
            );
          })}
        </div>
      </div>
      {days.length > 1 && (
        <div className="relative mt-1.5 h-4 text-micro text-steel tabular" aria-hidden>
          {days.map((d, i) =>
            ticks.has(i) ? (
              <span
                key={d.day}
                className="absolute top-0 whitespace-nowrap"
                style={
                  i === 0
                    ? { left: 0 }
                    : i === days.length - 1
                      ? { right: 0 }
                      : { left: `${((i + 0.5) / days.length) * 100}%`, transform: "translateX(-50%)" }
                }
              >
                {i === days.length - 1 ? "Today" : dayLabel.format(dateOf(d.day))}
              </span>
            ) : null,
          )}
        </div>
      )}
      <table className="sr-only">
        <caption>{metric === "cost" ? "Spend by day" : "Tokens by day"}</caption>
        <tbody>
          {days.map((d) => (
            <tr key={d.day}>
              <th scope="row">{longDay.format(dateOf(d.day))}</th>
              <td>{show(value(d))}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </figure>
  );
}
