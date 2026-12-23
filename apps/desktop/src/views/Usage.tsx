import {
  AudioLines,
  Bot,
  CalendarDays,
  ChartColumn,
  ChevronRight,
  Coins,
  Cpu,
  FolderOpen,
  Gauge,
  Layers,
  Plus,
  Timer,
  Trophy,
} from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { AccountAvatar } from "@/components/AccountAvatar";
import { PageHeader } from "@/components/PageHeader";
import { ProviderGlyph } from "@/components/ProviderGlyph";
import { StatusDot } from "@/components/StatusDot";
import { EmptyPane } from "@/components/ui/emptyPane";
import { Segmented } from "@/components/ui/segmented";
import { BarList, ShareBar, type BarDatum } from "@/components/usage/BarList";
import { useAssistantMonth } from "@/components/usage/BillingSummary";
import { BudgetBar } from "@/components/usage/BudgetBar";
import { DailyBars } from "@/components/usage/DailyBars";
import { TokenInsights } from "@/components/usage/TokenInsights";
import { KpiTile } from "@/components/usage/KpiTile";
import { foldRest, topAgents, usedBy, type UsageMetric } from "@/components/usage/usageRank";
import { UsageMeters } from "@/components/UsageMeter";
import { useBudgetStatus } from "@/hooks/useBudgetStatus";
import { api } from "@/lib/api";
import { splitCost } from "@/lib/costSplit";
import { formatCost, formatTokens, relativeTimeLong } from "@/lib/format";
import { identityFor } from "@/lib/identity";
import { providerRank, PROVIDERS } from "@/lib/providers";
import type { Agent, Provider, UsageRow } from "@/lib/types";
import { dailyTotals, modelKey, RANGE_DAYS, RANGE_OPTIONS, type UsageRange } from "@/lib/usageRange";
import { basename, prettyPath } from "@/lib/utils";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";

type Metric = UsageMetric;
type Group = "provider" | "account" | "project" | "model";

interface Bucket {
  key: string;
  cost: number;
  tokens: number;
  agents: number;
}

/**
 * What was used, from an agent's own total (counted as one agent) or from a usage-log row (counted in
 * turns). `agents` in a bucket sums `count`.
 */
interface Spend {
  provider: Provider;
  customAgentId?: string | null;
  accountId: string;
  projectPath: string;
  model?: string | null;
  costUsd: number;
  tokensUsed: number;
  count: number;
}

const fromAgent = (a: Agent): Spend => ({ ...a, count: 1 });
const fromRow = (r: UsageRow): Spend => ({ ...r, costUsd: r.usd, tokensUsed: r.tokens, count: r.turns });

function aggregate(items: Spend[], keyOf: (a: Spend) => string): Map<string, Bucket> {
  const map = new Map<string, Bucket>();
  for (const a of items) {
    const k = keyOf(a);
    const b = map.get(k) ?? { key: k, cost: 0, tokens: 0, agents: 0 };
    b.cost += a.costUsd;
    b.tokens += a.tokensUsed;
    b.agents += a.count;
    map.set(k, b);
  }
  return map;
}

/** "3 agents" for agent totals, "12 turns" for a period from the usage log. */
type Unit = "agent" | "turn";
const counted = (n: number, unit: Unit) => `${n} ${n === 1 ? unit : `${unit}s`}`;
/** The count under a bar; none for a log bucket without turns (spend logged before turns were). */
const countSub = (n: number, unit: Unit) => (n === 0 && unit === "turn" ? undefined : counted(n, unit));

function tip(title: ReactNode, b: Bucket, total: { cost: number; tokens: number }, metric: Metric, unit: Unit) {
  const share = metric === "cost" ? (total.cost ? b.cost / total.cost : 0) : total.tokens ? b.tokens / total.tokens : 0;
  return (
    <div className="space-y-0.5 py-0.5 tabular">
      <div className="font-medium">{title}</div>
      <div className="text-muted">
        {formatCost(b.cost)} · {formatTokens(b.tokens)} tokens
      </div>
      <div className="text-muted">
        {counted(b.agents, unit)} · {Math.round(share * 100)}% of{" "}
        {metric === "cost" ? "spend" : "tokens"}
      </div>
    </div>
  );
}

/** Bucket key for an agent's runtime: the provider, or one bucket per custom ACP agent. */
function runtimeKey(a: Pick<Spend, "provider" | "customAgentId">): string {
  return a.provider === "custom" ? `custom:${a.customAgentId ?? ""}` : a.provider;
}

function runtimeOf(key: string): { provider: Provider; customAgentId: string | null } {
  return key.startsWith("custom:")
    ? { provider: "custom", customAgentId: key.slice("custom:".length) || null }
    : { provider: key as Provider, customAgentId: null };
}

export function UsageView() {
  const agentsMap = useApp((s) => s.agents);
  const accounts = useApp((s) => s.accounts);
  const customAgents = useApp((s) => s.settings?.customAgents);
  const openAgent = useUi((s) => s.openAgent);
  const openSettings = useUi((s) => s.openSettings);
  const openNewAgent = useUi((s) => s.openNewAgent);
  const dailyCap = useApp((s) => s.settings?.dailyBudgetUsd);
  const dailyTokenCap = useApp((s) => s.settings?.dailyBudgetTokens);
  const dailyTurnCap = useApp((s) => s.settings?.dailyBudgetTurns);
  const [metric, setMetric] = useState<Metric>("cost");
  const [group, setGroup] = useState<Group>("provider");
  const [topOpen, setTopOpen] = useState(false);
  const [range, setRange] = useState<UsageRange>("all");
  const [history, setHistory] = useState<{ range: UsageRange; rows: UsageRow[] } | null>(null);

  const agents = useMemo(() => Object.values(agentsMap), [agentsMap]);
  // The usage log for the period: read again when the range or the set of agents changes, and when the
  // window comes back (agents keep spending while it's away). Never on a timer.
  useEffect(() => {
    let stale = false;
    const load = () =>
      api.usageHistory(RANGE_DAYS[range]).then(
        (rows) => !stale && setHistory({ range, rows }),
        () => !stale && setHistory({ range, rows: [] }),
      );
    void load();
    window.addEventListener("focus", load);
    return () => {
      stale = true;
      window.removeEventListener("focus", load);
    };
  }, [range, agents.length]);
  const ranged = range !== "all";
  const rows = history?.range === range ? history.rows : null;
  const unit: Unit = ranged ? "turn" : "agent";
  // A period reads the usage log. All reads the agents' totals, plus what deleted agents spent (only
  // the log still has that).
  const items = useMemo(
    () =>
      ranged
        ? (rows ?? []).map(fromRow)
        : [
            ...agents.map(fromAgent),
            ...(rows ?? []).filter((r) => r.deleted).map((r) => ({ ...fromRow(r), count: 0 })),
          ],
    [ranged, rows, agents],
  );
  const total = useMemo(
    () => ({
      cost: items.reduce((s, a) => s + a.costUsd, 0),
      tokens: items.reduce((s, a) => s + a.tokensUsed, 0),
    }),
    [items],
  );
  const lifetimeCost = useMemo(() => agents.reduce((s, a) => s + a.costUsd, 0), [agents]);
  const budget = useBudgetStatus(lifetimeCost);
  const val = (b: Bucket) => (metric === "cost" ? b.cost : b.tokens);
  const fmt = (b: Bucket) => (metric === "cost" ? formatCost(b.cost) : formatTokens(b.tokens));

  const byProvider = useMemo(() => aggregate(items, runtimeKey), [items]);
  // Custom agents have no sign-in account; bucket them by agent instead.
  const byAccount = useMemo(
    () => aggregate(items, (a) => (a.provider === "custom" ? runtimeKey(a) : a.accountId)),
    [items],
  );
  // Models come from the log only: an agent's total doesn't say which model spent it.
  const byModel = useMemo(() => aggregate((rows ?? []).map(fromRow), (r) => modelKey(r)), [rows]);
  const days = useMemo(() => (rows && range !== "today" ? dailyTotals(rows, RANGE_DAYS[range]) : null), [rows, range]);
  const logged = useMemo(() => (rows ?? []).reduce((s, r) => s + r.usd, 0), [rows]);
  // The log starts with the version that added it; older spend is only in the agents' totals.
  const partialLog = !ranged && rows !== null && logged < total.cost * 0.98 - 0.01;
  const identity = (key: string) => {
    const r = runtimeOf(key);
    return identityFor(r.provider, r.customAgentId, customAgents);
  };
  const runtimeKeys = [...byProvider.keys()].sort((a, b) => {
    const ra = runtimeOf(a);
    const rb = runtimeOf(b);
    return providerRank(ra.provider) - providerRank(rb.provider) || identity(a).name.localeCompare(identity(b).name);
  });
  const byProject = useMemo(() => aggregate(items, (a) => a.projectPath), [items]);

  const providerData: BarDatum[] = runtimeKeys.map((k) => {
    const b = byProvider.get(k)!;
    const id = identity(k);
    const r = runtimeOf(k);
    return {
      key: k,
      label: id.name,
      sub: countSub(b.agents, unit),
      icon: <ProviderGlyph provider={r.provider} customAgentId={r.customAgentId} size="xs" />,
      value: val(b),
      display: fmt(b),
      color: id.color,
      tooltip: tip(id.name, b, total, metric, unit),
    };
  });

  const accountData: BarDatum[] = [...byAccount.values()]
    .sort((a, b) => val(b) - val(a))
    .map((b) => {
      if (b.key.startsWith("custom:")) {
        const id = identity(b.key);
        const r = runtimeOf(b.key);
        return {
          key: b.key,
          label: id.name,
          sub: "No sign-in",
          icon: <ProviderGlyph provider="custom" customAgentId={r.customAgentId} size="xs" />,
          value: val(b),
          display: fmt(b),
          color: id.color,
          tooltip: tip(`${id.name} · custom agent`, b, total, metric, unit),
        };
      }
      const acc = accounts.find((a) => a.id === b.key);
      const name = acc?.name ?? "Removed account";
      return {
        key: b.key,
        label: name,
        sub: acc ? PROVIDERS[acc.provider].short : undefined,
        icon: acc ? <AccountAvatar account={acc} size={16} showProvider={false} /> : undefined,
        value: val(b),
        display: fmt(b),
        color: acc?.color ?? "var(--steel)",
        tooltip: tip(`${name}${acc ? ` · ${PROVIDERS[acc.provider].short}` : ""}`, b, total, metric, unit),
      };
    });

  // The eight biggest projects, then everything else in one row so the list still adds up.
  const projects = foldRest(
    [...byProject.values()].sort((a, b) => val(b) - val(a)),
    8,
  );
  const projectData: BarDatum[] = projects.shown.map((b) => ({
    key: b.key,
    label: basename(b.key),
    sub: countSub(b.agents, unit),
    icon: <FolderOpen className="h-3.5 w-3.5 shrink-0 text-steel" />,
    value: val(b),
    display: fmt(b),
    color: "var(--accent)",
    tooltip: tip(prettyPath(b.key), b, total, metric, unit),
  }));
  if (projects.rest) {
    const rest = projects.rest;
    const label = `${rest.count} more ${rest.count === 1 ? "project" : "projects"}`;
    projectData.push({
      key: rest.key,
      label,
      sub: countSub(rest.agents, unit),
      icon: <FolderOpen className="h-3.5 w-3.5 shrink-0 text-steel/60" />,
      value: val(rest),
      display: fmt(rest),
      color: "var(--steel)",
      tooltip: tip(label, rest, total, metric, unit),
    });
  }

  const models = foldRest(
    [...byModel.values()].filter((b) => val(b) > 0).sort((a, b) => val(b) - val(a)),
    8,
  );
  const modelData: BarDatum[] = models.shown.map((b) => ({
    key: b.key || "__unknown__",
    label: b.key || "Unknown model",
    sub: countSub(b.agents, "turn"),
    icon: <Cpu className="h-3.5 w-3.5 shrink-0 text-steel" />,
    value: val(b),
    display: fmt(b),
    color: b.key ? "var(--accent)" : "var(--steel)",
    tooltip: tip(b.key || "Unknown model", b, total, metric, "turn"),
  }));
  if (models.rest) {
    const rest = models.rest;
    const label = `${rest.count} more ${rest.count === 1 ? "model" : "models"}`;
    modelData.push({
      key: rest.key,
      label,
      sub: countSub(rest.agents, "turn"),
      icon: <Cpu className="h-3.5 w-3.5 shrink-0 text-steel/60" />,
      value: val(rest),
      display: fmt(rest),
      color: "var(--steel)",
      tooltip: tip(label, rest, total, metric, "turn"),
    });
  }
  const turns = items.reduce((s, a) => s + a.count, 0);
  const rangeLabel = RANGE_OPTIONS.find((o) => o.value === range)?.label.toLowerCase() ?? "";

  const top = topAgents(agents, metric);
  const topMax = Math.max(Number.EPSILON, ...top.map((a) => usedBy(a, metric)));
  const emptyLabel = metric === "cost" ? "Nothing spent yet" : "No tokens used yet";
  const showUsed = (a: Agent) => (metric === "cost" ? formatCost(a.costUsd) : formatTokens(a.tokensUsed));
  const live = agents.filter(
    (a) => a.status === "working" || a.status === "needs_permission" || a.status === "starting",
  ).length;
  const priciest = providerData.length ? [...byProvider.values()].sort((a, b) => b.cost - a.cost)[0] : null;
  const accountsInUse = new Set(agents.filter((a) => a.provider !== "custom").map((a) => a.accountId)).size;
  const split = splitCost(items, accounts);
  const metered = accounts.filter((a) => a.usage && (a.usage.primary || a.usage.secondary || a.usage.fable));

  if (agents.length === 0) {
    return (
      <div className="@container flex h-full flex-col">
        <PageHeader
          icon={<ChartColumn />}
          title="Usage"
          subtitle="Spend and tokens across providers, accounts and projects"
        />
        <EmptyPane
          icon={<Coins />}
          title="No usage yet"
          description="Once an agent has run, you'll see what it cost here, by account and project."
          actionIcon={<Plus />}
          actionLabel="New agent"
          onAction={() => openNewAgent()}
        />
      </div>
    );
  }

  const controls = (
    <>
      <Segmented<UsageRange>
        size="sm"
        aria-label="Period"
        value={range}
        onChange={setRange}
        options={RANGE_OPTIONS}
      />
      <Segmented<Metric>
        size="sm"
        aria-label="Metric"
        value={metric}
        onChange={setMetric}
        options={[
          { value: "cost", label: "Cost (USD)" },
          { value: "tokens", label: "Tokens" },
        ]}
      />
    </>
  );

  return (
    <div className="@container flex h-full flex-col">
      <PageHeader
        icon={<ChartColumn />}
        title="Usage"
        subtitle={
          <span className="whitespace-normal">
            {range === "all"
              ? "What your agents used since they were created, and what it would cost at API prices."
              : range === "today"
                ? "What your agents used today, and what it would cost at API prices."
                : `What your agents used in the last ${rangeLabel}, and what it would cost at API prices.`}
          </span>
        }
        right={<div className="hidden flex-wrap items-center gap-2 @2xl/ph:flex">{controls}</div>}
        below={<div className="flex flex-wrap items-center gap-2">{controls}</div>}
      />

      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-[1040px] space-y-3 px-4 pb-10 pt-4 @2xl:space-y-4 @2xl:px-6 @2xl:pb-16 @2xl:pt-6">
          {budget && (dailyCap != null || dailyTokenCap != null || dailyTurnCap != null) && (
            <BudgetBar status={budget} onConfigure={() => openSettings("budgets")} />
          )}

          <div className="grid grid-cols-2 gap-3 @3xl:grid-cols-4">
            <KpiTile
              icon={<Coins />}
              label="Billed (API keys)"
              value={formatCost(split.billed)}
              sub={split.billed > 0 ? "Charged per token" : "No API-key usage"}
            />
            <KpiTile
              icon={<Gauge />}
              label="Cost at API prices"
              value={formatCost(split.equivalent)}
              sub={
                split.equivalent > 0
                  ? "Subscriptions, not billed"
                  : priciest
                    ? `Most on ${identity(priciest.key).short}`
                    : undefined
              }
            />
            {ranged ? (
              <>
                <KpiTile
                  icon={<Cpu />}
                  label="Tokens"
                  value={formatTokens(total.tokens)}
                  sub={turns ? `${formatTokens(Math.round(total.tokens / turns))} per turn` : "No turns"}
                />
                <KpiTile
                  icon={<Bot />}
                  label="Turns"
                  value={turns}
                  sub={`${live} ${live === 1 ? "agent" : "agents"} live now`}
                />
              </>
            ) : (
              <>
                <KpiTile
                  icon={<Cpu />}
                  label="Tokens"
                  value={formatTokens(total.tokens)}
                  sub={`${formatTokens(Math.round(total.tokens / agents.length))} per agent`}
                />
                <KpiTile
                  icon={<Bot />}
                  label="Agents"
                  value={agents.length}
                  sub={`incl. archived · ${live} live · ${accountsInUse} ${accountsInUse === 1 ? "account" : "accounts"}`}
                />
              </>
            )}
          </div>

          {days && (
            <Panel title="By day" icon={<CalendarDays />}>
              <DailyBars days={days} metric={metric} />
              {partialLog && (
                <p className="mt-3 text-meta text-steel">
                  Days start when the usage log did; earlier spend is only in the agents' totals.
                </p>
              )}
            </Panel>
          )}

          {!ranged && <TokenInsights agents={agents} />}

          {metered.length > 0 && (
            <Panel title="Rate limits" icon={<Timer />} flush>
              <ul className="divide-y divide-line/70">
                {metered.map((acc) => (
                  <li key={acc.id} className="flex flex-wrap items-center gap-x-6 gap-y-2 px-4 py-3">
                    <div className="flex min-w-[180px] flex-1 items-center gap-2.5">
                      <AccountAvatar account={acc} size={24} />
                      <div className="min-w-0">
                        <div className="truncate text-body font-medium text-fg">
                          {acc.name}
                          <span className="ml-1.5 font-normal text-steel">{PROVIDERS[acc.provider].short}</span>
                        </div>
                        <div className="truncate text-meta text-steel">
                          {[
                            acc.usage?.plan ? capitalize(acc.usage.plan) : acc.status?.plan,
                            `updated ${relativeTimeLong(acc.usage?.updatedAt ?? Date.now())}`,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </div>
                      </div>
                    </div>
                    <UsageMeters usage={acc.usage} className="w-full max-w-[560px] @4xl:w-auto @4xl:flex-1" />
                  </li>
                ))}
              </ul>
              <p className="border-t border-line/70 px-4 py-2 text-meta text-steel">
                Reported by each provider when it exposes usage limits.
              </p>
            </Panel>
          )}

          <VoicePanel />

          <Panel
            title="Where it goes"
            icon={<Layers />}
            right={
              <Segmented<Group>
                size="sm"
                aria-label="Group by"
                value={group}
                onChange={setGroup}
                options={[
                  { value: "provider", label: "Provider" },
                  { value: "account", label: "Account" },
                  { value: "project", label: "Project" },
                  { value: "model", label: "Model" },
                ]}
              />
            }
          >
            {group === "provider" && (
              <div className="space-y-4">
                <ShareBar
                  segments={runtimeKeys.map((k) => {
                    const b = byProvider.get(k)!;
                    const id = identity(k);
                    return { key: k, label: id.name, value: val(b), display: fmt(b), color: id.color };
                  })}
                />
                <BarList data={providerData} emptyLabel={emptyLabel} />
              </div>
            )}
            {group === "account" && <BarList data={accountData} emptyLabel={emptyLabel} />}
            {group === "project" && <BarList data={projectData} emptyLabel={emptyLabel} />}
            {group === "model" && (
              <>
                <BarList data={modelData} emptyLabel={rows === null ? "Loading…" : emptyLabel} />
                {partialLog && modelData.length > 0 && (
                  <p className="mt-3 text-meta text-steel">
                    From the usage log, which started after some of this was spent.
                  </p>
                )}
              </>
            )}
          </Panel>

          {/* Agents' totals cover their whole life, so they'd mislead under a period. */}
          {!ranged && (
            <Panel
              title={metric === "cost" ? "Top agents by cost" : "Top agents by tokens"}
              icon={<Trophy />}
              flush
              open={topOpen}
              onToggle={() => setTopOpen((o) => !o)}
              hint={top[0] ? `${top[0].title} · ${showUsed(top[0])}` : emptyLabel}
            >
              {top.length === 0 ? (
                <p className="px-4 pb-4 pt-1 text-small text-steel">{emptyLabel}</p>
              ) : (
                <table className="w-full text-small">
                  <thead>
                    <tr className="border-b border-line text-left eyebrow text-steel">
                      <th className="w-10 py-2 pl-4 font-medium">#</th>
                      <th className="py-2 font-medium">Agent</th>
                      <th className="hidden w-[150px] py-2 font-medium @2xl:table-cell">Account</th>
                      <th className="hidden w-[90px] py-2 pr-4 text-right font-medium @md:table-cell">
                        {metric === "cost" ? "Tokens" : "Cost"}
                      </th>
                      <th className="w-[84px] py-2 pr-4 text-right font-medium @lg:w-[180px]">
                        {metric === "cost" ? "Cost" : "Tokens"}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {top.map((a, i) => {
                      const acc = accounts.find((x) => x.id === a.accountId);
                      return (
                        <tr
                          key={a.id}
                          tabIndex={0}
                          onClick={() => openAgent(a.id)}
                          aria-label={`Open ${a.title}`}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" || e.key === " ") {
                              e.preventDefault();
                              openAgent(a.id);
                            }
                          }}
                          className="cursor-default border-b border-line/60 transition-colors last:border-0 hover:bg-raised/50 focus-visible:bg-raised/60 focus-visible:outline-none"
                        >
                          <td className="py-2.5 pl-4 text-steel tabular">{i + 1}</td>
                          <td className="max-w-0 py-2.5 pr-3">
                            <div className="flex min-w-0 items-center gap-2">
                              <ProviderGlyph provider={a.provider} customAgentId={a.customAgentId} size="xs" />
                              <span className="truncate text-fg">{a.title}</span>
                              <StatusDot status={a.status} size={6} />
                              <span className="hidden truncate text-meta text-steel @4xl:inline">
                                {basename(a.projectPath)}
                              </span>
                            </div>
                          </td>
                          <td className="hidden py-2.5 pr-3 @2xl:table-cell">
                            {acc ? (
                              <span className="flex items-center gap-1.5 text-muted">
                                <AccountAvatar account={acc} size={14} showProvider={false} />
                                <span className="truncate">{acc.name}</span>
                              </span>
                            ) : a.provider === "custom" ? (
                              <span className="truncate text-steel">{identity(runtimeKey(a)).name}</span>
                            ) : (
                              <span className="text-steel">—</span>
                            )}
                          </td>
                          <td className="hidden py-2.5 pr-4 text-right text-muted tabular @md:table-cell">
                            {metric === "cost" ? formatTokens(a.tokensUsed) : formatCost(a.costUsd)}
                          </td>
                          <td className="py-2.5 pr-4">
                            <div className="flex items-center justify-end gap-2.5">
                              <span className="hidden h-1.5 w-20 overflow-hidden rounded-sm bg-raised/70 @lg:block">
                                <span
                                  className="block h-full rounded-sm"
                                  style={{
                                    width: `${(usedBy(a, metric) / topMax) * 100}%`,
                                    background: identity(runtimeKey(a)).color,
                                  }}
                                />
                              </span>
                              <span className="w-14 text-right font-medium text-fg tabular">{showUsed(a)}</span>
                            </div>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
            </Panel>
          )}
        </div>
      </div>
    </div>
  );
}

function capitalize(s: string) {
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** The voice assistant's month. It isn't an agent, so none of it is in the numbers above. */
function VoicePanel() {
  const month = useAssistantMonth();
  if (!month?.sessions) return null;
  return (
    <Panel title="Voice assistant" icon={<AudioLines />}>
      <div className="flex flex-wrap items-baseline justify-between gap-x-6 gap-y-1 text-body text-fg">
        <span className="tabular">
          {Math.round(month.seconds / 60)} min in {month.sessions} {month.sessions === 1 ? "session" : "sessions"} this
          month
        </span>
        <span className="tabular">
          ~{formatCost(month.costUsd)} <span className="text-steel">estimate</span>
        </span>
      </div>
      <p className="mt-2 text-meta text-steel">
        Billed to your OpenAI API key. Not part of the agents' totals here or of the daily budget.
      </p>
    </Panel>
  );
}

function Panel({
  title,
  icon,
  children,
  flush,
  right,
  open,
  onToggle,
  hint,
}: {
  title: string;
  icon: ReactNode;
  children: ReactNode;
  flush?: boolean;
  right?: ReactNode;
  /** Set with onToggle to make the panel a fold: collapsed it shows only its title and `hint`. */
  open?: boolean;
  onToggle?: () => void;
  hint?: string;
}) {
  const heading = (
    <>
      {onToggle && (
        <ChevronRight className={`!h-3.5 !w-3.5 transition-transform duration-150 ${open ? "rotate-90" : ""}`} />
      )}
      {icon}
      {title}
      {onToggle && !open && hint && (
        <span className="ml-1 min-w-0 truncate text-meta font-normal normal-case tracking-normal text-muted">
          {hint}
        </span>
      )}
    </>
  );
  const headingClass = "flex min-w-0 items-center gap-2 eyebrow text-steel [&_svg]:h-3.5 [&_svg]:w-3.5";
  return (
    <section className="rounded-xl border border-line bg-card edge">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-4 pb-2 pt-3.5">
        {onToggle ? (
          <h2 className="min-w-0 flex-1">
            <button
              type="button"
              aria-expanded={open}
              onClick={onToggle}
              className={`${headingClass} w-full rounded text-left transition-colors hover:text-fg`}
            >
              {heading}
            </button>
          </h2>
        ) : (
          <h2 className={headingClass}>{heading}</h2>
        )}
        {right}
      </div>
      {(!onToggle || open) && <div className={flush ? "" : "px-4 pb-4 pt-1"}>{children}</div>}
    </section>
  );
}
