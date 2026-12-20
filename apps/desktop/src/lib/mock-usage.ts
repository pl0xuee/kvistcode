// The browser mock's usage ledger: each seeded agent's spend spread over the days it was active, plus
// two agents that were deleted since (their spend is only in the ledger).
import type { Agent, UsageRow } from "./types";

const DAY = 86_400_000;

function dayOf(ms: number): string {
  return new Date(ms).toLocaleDateString("en-CA");
}

function modelOf(a: Agent): string | null {
  const opt = a.configOptions.find((o) => o.category === "model" || o.id === "model");
  if (opt) return opt.options.find((c) => c.value === opt.currentValue)?.name ?? opt.currentValue;
  return a.model ?? null;
}

export function mockUsageHistory(agents: Agent[], days?: number | null): UsageRow[] {
  const now = Date.now();
  const rows: UsageRow[] = [];
  for (const a of agents) {
    const start = new Date(a.createdAt).setHours(0, 0, 0, 0);
    const end = Math.max(a.lastActivityAt, a.createdAt);
    const spanDays = Math.min(30, Math.floor((end - start) / DAY) + 1);
    for (let i = 0; i < spanDays; i++) {
      const share = 1 / spanDays;
      rows.push({
        day: dayOf(end - i * DAY),
        provider: a.provider,
        accountId: a.accountId,
        customAgentId: a.customAgentId,
        projectPath: a.projectPath,
        model: modelOf(a),
        usd: a.costUsd * share,
        tokens: Math.round(a.tokensUsed * share),
        // Seeded agents don't count their turns: about one per 60k tokens, at least one on a day with use.
        turns:
          a.tokensUsed > 0 ? Math.max(1, Math.round((a.turns ?? Math.ceil(a.tokensUsed / 60_000)) * share)) : 0,
        deleted: false,
      });
    }
  }
  const first = agents[0];
  if (first) {
    for (const [ago, usd, tokens] of [
      [9, 2.4, 410_000],
      [16, 1.1, 180_000],
    ] as const) {
      rows.push({
        day: dayOf(now - ago * DAY),
        provider: first.provider,
        accountId: first.accountId,
        customAgentId: null,
        projectPath: first.projectPath,
        model: modelOf(first),
        usd,
        tokens,
        turns: 6,
        deleted: true,
      });
    }
  }
  const since = days ? dayOf(now - (Math.max(1, days) - 1) * DAY) : "";
  return rows.filter((r) => r.day >= since).sort((x, y) => x.day.localeCompare(y.day));
}
