import { useEffect, useState } from "react";
import { cn } from "@/lib/cn";
import { askAgentAbout, markPrReady, MERGE_METHODS, mergePr, readMergeTarget, useCan, type MergeMethod, type MergeTarget } from "@/lib/commands";
import { storage } from "@/lib/storage";
import { useStore } from "@/lib/store";
import { prActions, type PrChipModel } from "@/lib/prChip";
import type { Agent, PhonePr } from "@/lib/types";
import { Icon, Spinner, type IconName } from "./Icon";
import { Sheet } from "./Sheet";
import { Button } from "./ui";

const METHOD_KEY = "kvistcode.mergeMethod";

function savedMethod(): MergeMethod {
  const v = storage.get(METHOD_KEY);
  return v === "merge" || v === "rebase" ? v : "squash";
}

/**
 * The PR chip's sheet: ask the agent to fix failing checks or address review comments, take a draft
 * out of draft, or merge. Shown only where the server runs these commands (see lib/commands).
 */
export function PrSheet({ agent, pr, chip, open, onClose }: { agent: Agent; pr: PhonePr; chip: PrChipModel; open: boolean; onClose: () => void }) {
  const [merging, setMerging] = useState(false);
  useEffect(() => {
    if (!open) setMerging(false);
  }, [open]);
  return (
    <Sheet open={open} onClose={onClose} title={`#${pr.number} · ${chip.state}`} description={pr.title || agent.title}>
      {merging ? <MergeStep agent={agent} pr={pr} onBack={() => setMerging(false)} onDone={onClose} /> : <Actions agent={agent} pr={pr} chip={chip} onClose={onClose} onMerge={() => setMerging(true)} />}
    </Sheet>
  );
}

function Row({ icon, label, hint, busy, onClick, tone }: { icon: IconName; label: string; hint?: string; busy?: boolean; onClick: () => void; tone?: "accent" }) {
  return (
    <button
      type="button"
      disabled={busy}
      onClick={onClick}
      className="press-row flex min-h-14 w-full items-center gap-3 border-t border-line/70 px-4 py-2 text-left first:border-t-0 disabled:opacity-60"
    >
      {busy ? <Spinner size={18} className="shrink-0 text-steel" /> : <Icon name={icon} size={18} className={cn("shrink-0", tone === "accent" ? "text-accent" : "text-steel")} />}
      <span className="min-w-0 flex-1">
        <span className="block text-copy text-fg">{label}</span>
        {hint && <span className="block text-caption text-steel">{hint}</span>}
      </span>
    </button>
  );
}

function Actions({ agent, pr, chip, onClose, onMerge }: { agent: Agent; pr: PhonePr; chip: PrChipModel; onClose: () => void; onMerge: () => void }) {
  const busy = useStore((s) => s.busy);
  const can = useCan("pr_fix_ci_prompt", "pr_review_prompt", "pr_mark_ready", "pr_merge", "pr_status");
  const actions = can ? prActions(pr) : [];
  const facts = [chip.checks, chip.review].filter(Boolean).join(" · ");
  return (
    <div className="space-y-3">
      {facts && <p className="px-1 text-body text-muted">{facts}</p>}
      {actions.length > 0 && (
        <div className="overflow-hidden rounded-2xl border border-line bg-card">
          {actions.includes("fix_ci") && (
            <Row
              icon="sparkle"
              tone="accent"
              label="Ask the agent to fix CI"
              hint="Sends the agent the logs of the failing checks"
              busy={!!busy[`pr-ask:${agent.id}`]}
              onClick={async () => {
                if (await askAgentAbout(agent, "ci")) onClose();
              }}
            />
          )}
          {actions.includes("review") && (
            <Row
              icon="sparkle"
              tone="accent"
              label="Address review comments"
              hint="Sends the open comments to the agent"
              busy={!!busy[`pr-ask:${agent.id}`]}
              onClick={async () => {
                if (await askAgentAbout(agent, "review")) onClose();
              }}
            />
          )}
          {actions.includes("ready") && (
            <Row
              icon="check"
              label="Mark ready for review"
              busy={!!busy[`pr-ready:${agent.id}`]}
              onClick={async () => {
                if (await markPrReady(agent.id)) onClose();
              }}
            />
          )}
          {actions.includes("merge") && <Row icon="branch" label="Merge…" hint="On GitHub, after a fresh look at the PR" onClick={onMerge} />}
        </div>
      )}
      {chip.url && (
        <a
          href={chip.url}
          target="_blank"
          rel="noopener noreferrer"
          className="press flex h-11 items-center justify-center gap-2 rounded-xl border border-line-strong text-copy font-medium text-fg"
        >
          Open on GitHub
          <Icon name="arrowUpRight" size={16} className="text-steel" />
        </a>
      )}
    </div>
  );
}

/**
 * Pick how, then merge. The PR is read again from GitHub first and the merge is pinned to that read's head
 * commit: a push that lands in between is refused by GitHub instead of being merged unseen.
 */
function MergeStep({ agent, pr, onBack, onDone }: { agent: Agent; pr: PhonePr; onBack: () => void; onDone: () => void }) {
  const [method, setMethod] = useState<MergeMethod>(savedMethod);
  const [target, setTarget] = useState<MergeTarget | null | "loading">("loading");
  const merging = useStore((s) => !!s.busy[`pr-merge:${agent.id}`]);
  useEffect(() => {
    let live = true;
    void readMergeTarget(agent.id).then((t) => live && setTarget(t));
    return () => {
      live = false;
    };
  }, [agent.id]);
  const base = (target !== "loading" && target?.base) || agent.baseBranch || "the base branch";
  const cautions = [
    pr.summary.overall === "failing" && `${pr.summary.failing} ${pr.summary.failing === 1 ? "check is" : "checks are"} failing.`,
    pr.summary.overall === "pending" && "Checks are still running.",
    pr.review === "changes_requested" && "A reviewer asked for changes.",
    pr.mergeState === "dirty" && `It conflicts with ${base}: GitHub won't merge it until that's fixed.`,
  ].filter((c): c is string => !!c);
  const sha = target !== "loading" && target?.state === "open" ? target.headSha : null;
  return (
    <div className="space-y-3">
      <div role="radiogroup" aria-label="How to merge" className="space-y-1.5">
        {MERGE_METHODS.map((o) => (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={method === o.value}
            disabled={merging}
            onClick={() => setMethod(o.value)}
            className={cn("press flex w-full items-center gap-3 rounded-xl border px-3.5 py-2.5 text-left", method === o.value ? "border-accent/50 bg-accent/8" : "border-line bg-card")}
          >
            <span aria-hidden className={cn("flex h-4 w-4 shrink-0 items-center justify-center rounded-full border", method === o.value ? "border-accent" : "border-line-strong")}>
              {method === o.value && <span className="h-2 w-2 rounded-full bg-accent" />}
            </span>
            <span className="min-w-0">
              <span className="block text-copy font-medium text-fg">{o.label}</span>
              <span className="block text-caption text-steel">{o.hint}</span>
            </span>
          </button>
        ))}
      </div>
      {target === "loading" ? (
        <p role="status" className="flex items-center gap-2 px-1 text-body text-muted">
          <Spinner size={14} /> Checking GitHub for the latest commit…
        </p>
      ) : !target ? (
        <p className="px-1 text-body text-warn">Couldn't read the pull request just now, so there's no commit to pin the merge to. Try again in a moment.</p>
      ) : target.state !== "open" ? (
        <p className="px-1 text-body text-muted">This pull request isn't open any more, so there's nothing to merge.</p>
      ) : !target.headSha ? (
        <p className="px-1 text-body text-warn">GitHub didn't say which commit this pull request is on. Merge it on GitHub.</p>
      ) : (
        <p className="px-1 text-body text-muted">
          Merges commit <span className="font-mono text-fg">{target.headSha.slice(0, 7)}</span> into {base}.
        </p>
      )}
      {cautions.length > 0 && (
        <ul className="space-y-1 rounded-xl border border-warn/30 bg-warn/8 px-3.5 py-2.5 text-body text-warn">
          {cautions.map((c) => (
            <li key={c}>{c}</li>
          ))}
        </ul>
      )}
      <div className="grid grid-cols-2 gap-2">
        <Button size="lg" variant="secondary" disabled={merging} onClick={onBack}>
          Back
        </Button>
        <Button
          size="lg"
          variant="primary"
          loading={merging}
          disabled={!sha}
          onClick={async () => {
            if (!sha) return;
            storage.set(METHOD_KEY, method);
            if (await mergePr(agent.id, method, sha)) onDone();
          }}
        >
          Merge
        </Button>
      </div>
    </div>
  );
}
