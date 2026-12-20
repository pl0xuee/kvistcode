import { useState } from "react";
import { criticalCount, findingPlace, reviewBadge, reviewerLabel, SEVERITY, sortFindings, type ReviewTone } from "@/lib/autoReview";
import { cn } from "@/lib/cn";
import { dismissFinding, sendFindings, useCan } from "@/lib/commands";
import { plural, relativeTime } from "@/lib/format";
import { useNow } from "@/lib/hooks";
import { useStore } from "@/lib/store";
import type { Agent, AutoReviewFinding, AutoReviewState } from "@/lib/types";
import { Icon, Spinner, type IconName } from "./Icon";
import { Button } from "./ui";

const TONE: Record<ReviewTone | "steel", string> = {
  accent: "border-accent/35 bg-accent/10 text-accent",
  ok: "border-ok/30 bg-ok/10 text-ok",
  warn: "border-warn/35 bg-warn/10 text-warn",
  err: "border-err/35 bg-err/10 text-err",
  steel: "border-line-strong bg-raised text-muted",
};

const BADGE_ICON: Record<ReviewTone, IconName> = { accent: "shield", ok: "shieldCheck", warn: "shield", err: "shieldX" };

/** The automatic review in one small pill: "Reviewing", "Reviewed", "3 findings". */
export function ReviewBadge({ state, className }: { state: AutoReviewState | null | undefined; className?: string }) {
  const badge = reviewBadge(state);
  if (!badge || !state) return null;
  return (
    <span
      className={cn("inline-flex h-[22px] shrink-0 items-center gap-1 rounded-md border px-1.5 text-[12px] leading-4 font-medium whitespace-nowrap", TONE[badge.tone], className)}
      title={`Reviewed by ${reviewerLabel(state)}`}
    >
      {state.status === "running" ? <Spinner size={11} /> : <Icon name={BADGE_ICON[badge.tone]} size={12} strokeWidth={2.2} />}
      <span className="sr-only">Automatic review: </span>
      {badge.label}
    </span>
  );
}

/**
 * The automatic review at the top of Review: what the other provider found, most severe first. Where the server
 * runs the commands each finding can go to the agent to fix, or be dismissed; tapping a place opens that file.
 */
export function FindingsSection({ agent, onOpenFile }: { agent: Agent; onOpenFile: (path: string) => void }) {
  const state = agent.autoReviewState;
  const now = useNow();
  const canSend = useCan("send_auto_review_findings");
  const canDismiss = useCan("dismiss_auto_review_finding");
  const sendingAll = useStore((s) => !!s.busy[`findings:${agent.id}`]);
  if (!state) return null;
  const findings = sortFindings(state.findings);
  const critical = criticalCount(state);
  const tone: ReviewTone =
    state.status === "running" ? "accent" : state.status === "failed" || critical > 0 ? "err" : findings.length ? "warn" : "ok";
  const border = { accent: "border-accent/35", ok: "border-ok/30", warn: "border-warn/35", err: "border-err/40" }[tone];
  const headline =
    state.status === "running"
      ? "Reviewing these changes…"
      : state.status === "failed"
        ? "The review didn't finish"
        : findings.length
          ? `${plural(findings.length, "finding")}${critical ? ` · ${critical} critical` : ""}`
          : "No problems found";
  const detail = state.status === "failed" ? state.error || state.summary : state.summary;

  return (
    <section aria-label="Automatic review" className={cn("overflow-hidden rounded-2xl border bg-panel edge", border)}>
      <div className="flex items-start gap-3 px-4 pt-3.5 pb-3">
        <span className={cn("mt-px inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border", TONE[tone])}>
          {state.status === "running" ? <Spinner size={14} /> : <Icon name={BADGE_ICON[tone]} size={16} />}
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-[15px] leading-5 font-semibold text-fg">{headline}</p>
          <p className="mt-0.5 text-[12.5px] leading-4 text-steel">
            Reviewed by {reviewerLabel(state)}
            {state.status !== "running" && ` · ${relativeTime(state.checkedAt, now)}`}
          </p>
          {detail && <p className="mt-1.5 text-[13.5px] leading-5 break-words text-muted">{detail}</p>}
        </div>
      </div>
      {findings.length > 0 && (
        <ul className="border-t border-line/70">
          {findings.map((f, i) => (
            <Finding
              key={f.id}
              agentId={agent.id}
              finding={f}
              first={i === 0}
              canSend={canSend}
              canDismiss={canDismiss}
              onOpenFile={onOpenFile}
            />
          ))}
        </ul>
      )}
      {canSend && findings.length > 1 && (
        <div className="border-t border-line/70 px-4 py-3">
          <Button size="md" variant="primary" icon="arrowUp" loading={sendingAll} className="w-full" onClick={() => void sendFindings(agent.id, [])}>
            Send all {findings.length} to the agent
          </Button>
        </div>
      )}
    </section>
  );
}

function Finding({
  agentId,
  finding,
  first,
  canSend,
  canDismiss,
  onOpenFile,
}: {
  agentId: string;
  finding: AutoReviewFinding;
  first: boolean;
  canSend: boolean;
  canDismiss: boolean;
  onOpenFile: (path: string) => void;
}) {
  const busy = useStore((s) => !!s.busy[`finding:${finding.id}`] || !!s.busy[`findings:${agentId}`]);
  const [full, setFull] = useState(false);
  const sev = SEVERITY[finding.severity];
  const long = finding.body.length > 180;
  return (
    <li className={cn("px-4 py-3", !first && "border-t border-line/60")}>
      <div className="flex items-center gap-2">
        <span className={cn("inline-flex h-5 shrink-0 items-center rounded-md border px-1.5 text-[11.5px] leading-4 font-semibold", TONE[sev.tone])}>{sev.label}</span>
        <button
          type="button"
          onClick={() => onOpenFile(finding.path)}
          className="press hit relative min-w-0 truncate font-mono text-[12px] leading-4 text-accent"
          title={findingPlace(finding)}
        >
          {findingPlace(finding)}
        </button>
      </div>
      <p className="mt-1.5 text-[14.5px] leading-5 font-medium break-words text-fg">{finding.title}</p>
      {finding.body && (
        <p className={cn("mt-1 text-[13.5px] leading-5 break-words text-muted", long && !full && "line-clamp-3")}>{finding.body}</p>
      )}
      {long && (
        <button type="button" aria-expanded={full} onClick={() => setFull((v) => !v)} className="press hit relative mt-0.5 h-8 text-[13px] font-medium text-accent">
          {full ? "Show less" : "Show more"}
        </button>
      )}
      {(canSend || canDismiss) && (
        <div className="mt-2 flex gap-2">
          {canSend && (
            <Button size="sm" variant="secondary" icon="arrowUp" disabled={busy} onClick={() => void sendFindings(agentId, [finding.id])}>
              Send to agent
            </Button>
          )}
          {canDismiss && (
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void dismissFinding(agentId, finding.id)}>
              Dismiss
            </Button>
          )}
        </div>
      )}
    </li>
  );
}
