import { memo, useEffect, useMemo, useState } from "react";
import { Icon } from "@/components/Icon";
import { cn } from "@/lib/cn";
import { useCan } from "@/lib/commands";
import { loadPr } from "@/lib/phoneActions";
import { hasBranch, PR_POLL_MS, prChip, type PrTone } from "@/lib/prChip";
import { useStore } from "@/lib/store";
import type { Agent } from "@/lib/types";
import { PrSheet } from "./PrSheet";

const TONE: Record<PrTone, string> = {
  ok: "text-ok",
  warn: "text-warn",
  err: "text-err",
  accent: "text-accent",
  muted: "text-muted",
};

/** Asks for the agent's PR status now, when the phone comes back to the screen, and every minute while it is open. */
function usePrStatus(agent: Agent, on = true) {
  const watch = on && hasBranch(agent);
  const id = agent.id;
  useEffect(() => {
    if (!watch) return;
    const visible = () => document.visibilityState === "visible";
    const ask = () => visible() && void loadPr(id);
    ask();
    const timer = setInterval(ask, PR_POLL_MS);
    document.addEventListener("visibilitychange", ask);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", ask);
    };
  }, [watch, id]);
}

/** Keeps the agent's PR status fresh (see usePrStatus) and says whether the chip has anything to show. */
export function usePrChipShown(agent: Agent, on = true): boolean {
  usePrStatus(agent, on);
  return useStore((s) => on && !!s.prs[agent.id]?.pr && !!prChip(s.prs[agent.id]));
}

/**
 * The agent's pull request as one chip: number, state, checks and review. Where the server runs the PR commands
 * (the headless server) a tap opens the PR sheet (fix CI, address comments, merge); elsewhere it opens the PR on
 * GitHub. Nothing is shown for a branch without a PR, or when GitHub can't be asked (the desktop says why).
 * `inline` sits in the wide layout's header line and keeps the status fresh itself; the phone's chip leads the
 * settings row, whose owner calls usePrChipShown.
 */
export const PrChip = memo(function PrChip({ agent, inline = false }: { agent: Agent; /** In the header line (headless wide layout). */ inline?: boolean }) {
  usePrStatus(agent, inline);
  const snap = useStore((s) => s.prs[agent.id]);
  const chip = useMemo(() => prChip(snap), [snap]);
  const actionable = useCan("pr_status");
  const [sheet, setSheet] = useState(false);
  if (!chip || !snap?.pr) return null;
  // Below 1280px the header line has no room for these next to the agent's name; the PR sheet shows them.
  const extraCls = cn("font-medium", inline && "max-xl:sr-only");
  const body = (
    <>
      <Icon name="branch" size={14} className="shrink-0 text-steel" />
      <span className="sr-only">Pull request </span>
      <span className="font-semibold text-fg tabular">{chip.number}</span>
      <span className="text-muted">{chip.state}</span>
      {chip.checks && <span className={cn(extraCls, TONE[chip.checksTone])}>{chip.checks}</span>}
      {chip.review && <span className={cn(extraCls, TONE[chip.reviewTone])}>{chip.review}</span>}
      {actionable ? (
        <Icon name="chevronRight" size={14} className="shrink-0 text-steel" />
      ) : (
        chip.url && (
          <>
            <span className="sr-only">, opens on GitHub</span>
            <Icon name="arrowUpRight" size={14} className="shrink-0 text-steel" />
          </>
        )
      )}
    </>
  );
  const cls = inline
    ? "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-md border border-line bg-card px-2 text-caption whitespace-nowrap"
    : "inline-flex h-8 shrink-0 items-center gap-2 rounded-full border border-line-strong bg-card px-3 text-caption whitespace-nowrap";
  const extra = inline ? "hover:border-line-strong" : "press hit relative";
  if (actionable)
    return (
      <>
        <button type="button" aria-haspopup="dialog" aria-label={`${chip.label}. Actions`} onClick={() => setSheet(true)} className={cn(extra, cls)}>
          {body}
        </button>
        <PrSheet agent={agent} pr={snap.pr} chip={chip} open={sheet} onClose={() => setSheet(false)} />
      </>
    );
  return chip.url ? (
    <a href={chip.url} target="_blank" rel="noopener noreferrer" className={cn(extra, cls)}>
      {body}
    </a>
  ) : (
    <span role="status" aria-label={chip.label} className={cls}>
      {body}
    </span>
  );
});
