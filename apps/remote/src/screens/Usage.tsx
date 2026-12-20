import { useEffect, useMemo, useState } from "react";
import { AccountDot, ProviderBadge } from "@/components/Identity";
import { Icon, Spinner } from "@/components/Icon";
import { ConnectionPill, TopBar } from "@/components/TopBar";
import { Button, IconButton } from "@/components/ui";
import { cn } from "@/lib/cn";
import { formatCost, formatTokens, plural, relativeTimeLong } from "@/lib/format";
import { useNow } from "@/lib/hooks";
import { safeColor } from "@/lib/meta";
import { checkAccount, loadUsage, setDailyBudget, setUsageDays } from "@/lib/phoneActions";
import { goBack } from "@/lib/router";
import { useStore } from "@/lib/store";
import type { RemoteAccount } from "@/lib/types";
import {
  billingOf,
  budgetRows,
  hasDailyBudget,
  planLabel,
  providerName,
  resetsIn,
  serverSignInHint,
  signInLabel,
  signInReason,
  sortAccounts,
  spendByAccount,
  usageMeters,
  usageState,
  type BudgetRow,
  type Meter,
  type Spend,
} from "@/lib/usage";
import { hw, isHeadless } from "@/lib/host";
import { dailyTotals, groupRows, modelKey, type DayTotal } from "@shared/usageRange";

/** How often the open Usage screen reads again while the page is on screen. */
const REFRESH_MS = 30_000;

/**
 * Usage per account: the windows each provider last reported (5-hour, weekly, …) and what the account's
 * agents used, with today against the daily limits on top. Everything comes from what Kvistcode on the
 * computer already holds; reading it asks no provider anything.
 */
export function Usage() {
  const accounts = useStore((s) => s.accounts);
  const agents = useStore((s) => s.agents);
  const budget = useStore((s) => s.budget);
  const usageAt = useStore((s) => s.usageAt);
  const unsupported = useStore((s) => s.usageUnsupported);
  const now = useNow();
  // Only a paired phone may read usage; a reload opens here before the session is known.
  const owner = useStore((s) => s.session?.scope === "owner");

  // Read on open, then every half minute while the page is visible; a hidden page asks nothing.
  useEffect(() => {
    if (!owner) return;
    void loadUsage();
    const id = setInterval(() => {
      if (document.visibilityState === "visible") void loadUsage();
    }, REFRESH_MS);
    const onVisible = () => {
      if (document.visibilityState === "visible") void loadUsage();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearInterval(id);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [owner]);

  const list = useMemo(() => sortAccounts(Object.values(accounts)), [accounts]);
  const spend = useMemo(() => spendByAccount(Object.values(agents)), [agents]);
  const rows = budgetRows(budget);

  let body;
  if (unsupported) {
    body = <Notice>{hw("Update Kvistcode on your computer to see usage here.")}</Notice>;
  } else if (!list.length) {
    body = <Notice>{hw("No accounts yet. Add one in Kvistcode on your computer.")}</Notice>;
  } else {
    body = (
      <div className="space-y-6">
        {rows.length > 0 && (
          <section aria-labelledby="usage-today">
            <SectionTitle id="usage-today">Today</SectionTitle>
            <div className="lifted rounded-[14px] border border-line px-4 py-3">
              <ul className="space-y-3">
                {rows.map((r) => (
                  <BudgetLine key={r.key} row={r} />
                ))}
              </ul>
              {/* The headless server has no other place to set it; with the desktop app it stays in Settings. */}
              {isHeadless() ? (
                <DailyLimit cap={budget?.dailyBudgetUsd ?? null} anyLimit={hasDailyBudget(budget)} />
              ) : (
                !hasDailyBudget(budget) && <p className="mt-3 text-[12.5px] leading-[18px] text-steel">{hw("No daily limit is set. Set one in Kvistcode on your computer.")}</p>
              )}
            </div>
          </section>
        )}
        <SpendSection />
        <section aria-labelledby="usage-accounts">
          <SectionTitle id="usage-accounts">Accounts</SectionTitle>
          <ul className="space-y-3">
            {list.map((a) => (
              <li key={a.id}>
                <AccountCard account={a} spend={spend.get(a.id)} now={now} />
              </li>
            ))}
          </ul>
        </section>
        <p className="px-1 text-[12.5px] leading-[18px] text-steel">
          Limits are what each provider last reported while an agent ran. A sign-in plan's cost is what the same use would cost through the API, not a bill.
        </p>
      </div>
    );
  }

  return (
    <div className="flex min-h-dvh flex-col">
      <TopBar left={<IconButton icon="chevronLeft" label="Back to agents" onClick={goBack} />} right={<ConnectionPill quiet className="mr-2" />}>
        <div className="min-w-0">
          <h1 className="text-[17px] leading-[22px] font-semibold text-fg">Usage</h1>
          <p className="truncate text-[12px] leading-tight text-muted">
            {usageAt ? `Updated ${relativeTimeLong(usageAt, now)}` : list.length ? plural(list.length, "account") : "Accounts and limits"}
          </p>
        </div>
      </TopBar>
      <main className="mx-auto w-full max-w-[860px] flex-1 px-safe pt-4 pb-[calc(24px+var(--safe-bottom))]">{body}</main>
    </div>
  );
}

/** The daily spending limit, set or changed in place. */
function DailyLimit({ cap, anyLimit }: { cap: number | null; anyLimit: boolean }) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const busy = useStore((s) => !!s.busy["daily-budget"]);
  const amount = Number(value.trim().replace(/^\$/, "").replace(",", "."));
  const valid = value.trim() !== "" && Number.isFinite(amount) && amount > 0 && amount <= 1_000_000;
  const save = async (usd: number | null) => {
    if (await setDailyBudget(usd)) setEditing(false);
  };

  if (!editing) {
    return (
      <div className="mt-3 flex items-center justify-between gap-3 border-t border-line/60 pt-3">
        <p className="min-w-0 text-[12.5px] leading-[18px] text-steel">
          {cap !== null ? `Daily spending limit: ${formatCost(cap)}` : anyLimit ? "No daily spending limit." : "No daily limit is set."}
        </p>
        <Button
          size="sm"
          variant="outline"
          onClick={() => {
            setValue(cap !== null ? String(cap) : "");
            setEditing(true);
          }}
        >
          {cap !== null ? "Change" : "Set a limit"}
        </Button>
      </div>
    );
  }
  return (
    <form
      className="mt-3 border-t border-line/60 pt-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (valid) void save(Math.round(amount * 100) / 100);
      }}
    >
      <label htmlFor="daily-limit" className="block text-[12.5px] leading-[18px] text-steel">
        Daily spending limit, in dollars
      </label>
      <div className="mt-1.5 flex flex-wrap items-center gap-2">
        <div className="relative min-w-[8rem] flex-1">
          <span className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-[15px] text-steel">$</span>
          <input
            id="daily-limit"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setEditing(false);
            }}
            inputMode="decimal"
            autoComplete="off"
            autoFocus
            placeholder="20"
            aria-invalid={value.trim() !== "" && !valid}
            className="block h-10 w-full rounded-[10px] border border-line-strong bg-card pr-3 pl-7 text-[16px] text-fg tabular outline-none placeholder:text-steel focus:border-accent/60"
          />
        </div>
        <Button type="submit" size="sm" variant="primary" disabled={!valid} loading={busy}>
          Save
        </Button>
        {cap !== null && (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void save(null)}>
            Remove
          </Button>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(false)}>
          Cancel
        </Button>
      </div>
      {value.trim() !== "" && !valid && <p className="mt-1.5 text-[12.5px] text-err">Enter an amount above $0.</p>}
    </form>
  );
}

const PERIODS = [
  { days: 1, label: "Today" },
  { days: 7, label: "7 days" },
  { days: 30, label: "30 days" },
  { days: 0, label: "All" },
];

const dayName = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });
const shortDay = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const dateOf = (day: string) => {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d, 12);
};

/** Spend over a period from the usage log: the total, a bar per day and the split by model. */
function SpendSection() {
  const days = useStore((s) => s.usageDays);
  const history = useStore((s) => s.usageHistory);
  const [picked, setPicked] = useState<string | null>(null);
  const rows = history && history.days === days ? history.rows : null;
  const daily = useMemo(() => (rows && days !== 1 ? dailyTotals(rows, days) : null), [rows, days]);
  const models = useMemo(
    () =>
      rows
        ? [...groupRows(rows, modelKey).values()].filter((b) => b.cost > 0 || b.tokens > 0).sort((a, b) => b.cost - a.cost || b.tokens - a.tokens)
        : [],
    [rows],
  );
  // An older computer sends no log: nothing to show.
  if (!history) return null;
  const total = (rows ?? []).reduce((t, r) => ({ usd: t.usd + r.usd, tokens: t.tokens + r.tokens, turns: t.turns + r.turns }), { usd: 0, tokens: 0, turns: 0 });
  const max = Math.max(0, ...(daily ?? []).map((d) => d.usd));
  const shown = daily?.find((d) => d.day === picked) ?? null;
  const topModel = Math.max(0, ...models.map((m) => m.cost));

  return (
    <section aria-labelledby="usage-spend">
      <SectionTitle id="usage-spend">Spend</SectionTitle>
      <div role="radiogroup" aria-label="Period" className="mb-3 grid grid-cols-4 gap-1 rounded-xl border border-line bg-panel p-1">
        {PERIODS.map((p) => (
          <button
            key={p.days}
            type="button"
            role="radio"
            aria-checked={p.days === days}
            onClick={() => {
              setPicked(null);
              setUsageDays(p.days);
            }}
            className={cn(
              "press h-10 min-w-0 truncate rounded-lg px-2 text-[13.5px] font-medium",
              p.days === days ? "bg-fg/12 font-semibold text-fg shadow-[inset_0_0_0_1px_color-mix(in_srgb,var(--text-1)_20%,transparent)]" : "text-muted",
            )}
          >
            {p.label}
          </button>
        ))}
      </div>
      <div className="lifted rounded-[14px] border border-line px-4 py-3">
        {rows === null ? (
          <div className="flex h-[88px] items-center justify-center">
            <Spinner />
          </div>
        ) : (
          <>
            <div className="flex items-baseline justify-between gap-3">
              <span className="text-[22px] leading-[28px] font-semibold text-fg tabular">{formatCost(total.usd)}</span>
              <span className="truncate text-[12.5px] leading-[18px] text-steel tabular">
                {formatTokens(total.tokens)} tokens · {plural(total.turns, "turn")}
              </span>
            </div>
            {daily && max > 0 && <DayBars days={daily} max={max} picked={picked} onPick={setPicked} />}
            {daily && max > 0 && (
              <p className="mt-1 h-[18px] truncate text-[12.5px] leading-[18px] text-muted tabular" aria-live="polite">
                {shown ? `${dayName.format(dateOf(shown.day))}: ${formatCost(shown.usd)} · ${formatTokens(shown.tokens)} tokens` : "Tap a day for its spend."}
              </p>
            )}
            {models.length > 0 ? (
              <ul className="mt-3 space-y-2.5 border-t border-line/60 pt-3" aria-label="By model">
                {models.slice(0, 6).map((m) => (
                  <li key={m.key || "unknown"}>
                    <div className="flex items-baseline justify-between gap-3 text-[14px] leading-[20px]">
                      <span className="min-w-0 truncate text-fg">{m.key || "Unknown model"}</span>
                      <span className="shrink-0 font-medium text-fg tabular">{formatCost(m.cost)}</span>
                    </div>
                    <div className="mt-1 h-1.5 overflow-hidden rounded-[4px] bg-fg/10">
                      <div className="h-full rounded-[4px] bg-accent" style={{ width: `${topModel > 0 ? Math.max(1.5, (m.cost / topModel) * 100) : 0}%` }} />
                    </div>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="mt-2 text-[12.5px] leading-[18px] text-steel">Nothing used in this period.</p>
            )}
          </>
        )}
      </div>
    </section>
  );
}

/** A column per day; tapping one names it under the chart. */
function DayBars({ days, max, picked, onPick }: { days: DayTotal[]; max: number; picked: string | null; onPick: (day: string | null) => void }) {
  return (
    <div className="mt-3">
      <div className="flex h-24 items-stretch gap-[2px] border-b border-line">
        {days.map((d) => (
          <button
            key={d.day}
            type="button"
            aria-label={`${dayName.format(dateOf(d.day))}: ${formatCost(d.usd)}`}
            aria-pressed={picked === d.day}
            onClick={() => onPick(picked === d.day ? null : d.day)}
            className="flex min-w-0 flex-1 items-end"
          >
            <span
              className={cn("block w-full rounded-t-[4px]", picked === d.day ? "bg-accent" : "bg-accent/70")}
              style={{ height: d.usd > 0 ? `max(2px, ${(d.usd / max) * 100}%)` : 0 }}
            />
          </button>
        ))}
      </div>
      <div className="mt-1 flex justify-between text-[11px] leading-[14px] text-steel tabular" aria-hidden>
        <span>{shortDay.format(dateOf(days[0].day))}</span>
        <span>Today</span>
      </div>
    </div>
  );
}

function SectionTitle({ id, children }: { id: string; children: string }) {
  return (
    <h2 id={id} className="mb-2 px-1 text-[12px] leading-[16px] font-semibold tracking-[0.08em] text-steel uppercase">
      {children}
    </h2>
  );
}

function Notice({ children }: { children: string }) {
  return <p className="lifted rounded-[14px] border border-line px-4 py-4 text-[14px] leading-[20px] text-muted">{children}</p>;
}

const TONE: Record<string, string> = { ok: "var(--accent)", warn: "var(--warn)", err: "var(--err)", under: "var(--accent)", hit: "var(--err)" };

function Bar({ percent, color, label }: { percent: number; color: string; label: string }) {
  return (
    <span
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.min(100, percent)}
      className="meter-track block h-[6px] w-full overflow-hidden rounded-full"
    >
      {/* Scaled, not resized: a change only touches the compositor. */}
      <span className="block h-full w-full origin-left rounded-full" style={{ background: color, transform: `scaleX(${Math.min(100, Math.max(0, percent)) / 100})` }} />
    </span>
  );
}

function BudgetLine({ row }: { row: BudgetRow }) {
  const show = (n: number) => (row.key === "cost" ? formatCost(n) : row.key === "tokens" ? formatTokens(n) : String(Math.round(n)));
  return (
    <li>
      <div className="flex items-baseline justify-between gap-3 text-[14px] leading-[20px]">
        <span className="text-muted">{row.label}</span>
        <span className="tabular text-fg">
          {show(row.spent)}
          {row.cap !== null && <span className="text-steel"> of {show(row.cap)}</span>}
          {row.level !== "under" && <span className={cn("ml-1.5 font-semibold", row.level === "hit" ? "text-err" : "text-warn")}>{row.level === "hit" ? "Limit reached" : `${row.percent}%`}</span>}
        </span>
      </div>
      {row.percent !== null && (
        <div className="mt-1.5">
          <Bar percent={row.percent} color={TONE[row.level]} label={`${row.label}: ${row.percent}% of today's limit`} />
        </div>
      )}
    </li>
  );
}

function MeterLine({ meter, now }: { meter: Meter; now: number }) {
  const reset = resetsIn(meter.resetsAt, now);
  return (
    <li>
      <div className="flex items-baseline justify-between gap-3 text-[13.5px] leading-[18px]">
        <span className="text-fg/95">{meter.name}</span>
        <span className={cn("font-semibold tabular", meter.tone === "err" ? "text-err" : meter.tone === "warn" ? "text-warn" : "text-fg")}>{meter.usedPercent}%</span>
      </div>
      <div className="mt-1.5">
        <Bar percent={meter.usedPercent} color={TONE[meter.tone]} label={`${meter.name}: ${meter.usedPercent}% used`} />
      </div>
      {reset && <p className="mt-1 text-[12.5px] leading-[16px] text-steel">{reset}</p>}
    </li>
  );
}

function AccountCard({ account, spend, now }: { account: RemoteAccount; spend: Spend | undefined; now: number }) {
  const state = usageState(account);
  const plan = planLabel(account);
  const meters = state === "meters" ? usageMeters(account.usage) : [];
  const billing = billingOf(account);
  const updated = state === "meters" && account.usage?.updatedAt ? account.usage.updatedAt : null;
  const badge = signInLabel(account);
  const reason = signInReason(account);
  const hint = serverSignInHint(account, isHeadless());
  const checking = useStore((s) => !!s.busy[`check:${account.id}`]);
  return (
    <article className={cn("rounded-[14px] border border-line px-4 pt-3.5 pb-3.5", state === "signed_out" ? "bg-panel" : "lifted")}>
      <header className="flex items-center gap-3">
        <ProviderBadge agent={{ provider: account.provider, customAgentId: null }} size={36} />
        <div className="min-w-0 flex-1">
          <h3 className="flex min-w-0 items-center gap-1.5 text-[15.5px] leading-[20px] font-semibold text-fg">
            <AccountDot color={safeColor(account.color)} size={7} />
            <span className="truncate">{account.name}</span>
            <span className="shrink-0 font-normal text-steel">{providerName(account)}</span>
          </h3>
          <p className="truncate text-[12.5px] leading-[16px] text-steel">{[plan, updated ? `updated ${relativeTimeLong(updated, now)}` : null].filter(Boolean).join(" · ") || " "}</p>
        </div>
        {badge ? (
          <span className="inline-flex h-6 shrink-0 items-center gap-1 rounded-full bg-warn/14 px-2.5 text-[12px] font-semibold text-warn">
            <Icon name="alert" size={12} strokeWidth={2.2} />
            {badge}
          </span>
        ) : (
          <button
            type="button"
            aria-label={`Check ${account.name} again`}
            title="Check again"
            disabled={checking}
            onClick={() => void checkAccount(account.id)}
            className="-mr-1.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full text-steel hover:text-fg disabled:opacity-60"
          >
            {checking ? <Spinner size={15} /> : <Icon name="refresh" size={15} />}
          </button>
        )}
      </header>

      {state === "meters" && (
        <ul className="mt-3.5 space-y-3">
          {meters.map((m) => (
            <MeterLine key={m.key} meter={m} now={now} />
          ))}
        </ul>
      )}
      {state === "none" && <p className="mt-3 text-[13.5px] leading-[18px] text-muted">No usage reported yet. It shows after an agent runs on this account.</p>}
      {state === "unmetered" && (
        <p className="mt-3 text-[13.5px] leading-[18px] text-muted">{billing === "api" ? "Billed per token: no usage limits." : "No usage limits."}</p>
      )}
      {reason && (
        <div className="mt-3">
          <p className="text-[13.5px] leading-[18px] text-muted">{reason}</p>
          {hint && <p className="mt-1 text-[12.5px] leading-[18px] text-steel">{hint}</p>}
          <Button size="sm" variant="outline" icon="refresh" className="mt-2.5" loading={checking} onClick={() => void checkAccount(account.id)}>
            Check again
          </Button>
        </div>
      )}

      {spend && spend.agents > 0 && (
        <p className="mt-3 border-t border-line/70 pt-2.5 text-[13px] leading-[18px] text-muted tabular">
          {plural(spend.agents, "agent")} · {formatTokens(spend.tokens)} tokens
          {billing !== "local" && (
            <>
              {" · "}
              <span className="text-fg">{formatCost(spend.costUsd)}</span>
              {billing === "subscription" && <span className="text-steel"> API-equivalent</span>}
            </>
          )}
        </p>
      )}
    </article>
  );
}
