import { ChevronRight, ListChecks, MessageSquareX } from "lucide-react";
import { m } from "motion/react";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { useIdentity } from "@/hooks/useIdentity";
import { respondPermission } from "@/lib/actions";
import { api } from "@/lib/api";
import { planBody, planChoices, planResolution, planTitle, primaryFirst } from "@/lib/planApproval";
import type { Agent, PermissionOption, TimelineItem } from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { usePermissionUi } from "@/store/permissionUi";
import { useUi } from "@/store/ui";
import { Markdown } from "../Markdown";
import { Button } from "../ui/button";
import { Textarea } from "../ui/input";
import { Kbd } from "../ui/kbd";
import { Spinner } from "../ui/misc";
import { permissionKeyOptions } from "./usePermissionKeys";

type Item = Extract<TimelineItem, { kind: "permission" }>;

/**
 * Claude's plan mode asking to leave it: the plan as markdown, with the ways to approve it
 * (the adapter's own options, worded for what they do) and "Keep planning", which can carry
 * feedback: the plan is declined, then your note goes out as the next message. While the dock
 * above the message box holds those buttons, the card is the plan alone.
 */
export const PlanApprovalCard = memo(function PlanApprovalCard({
  item,
  agent,
  keyboard,
  latest,
  reasonOpen,
  onReasonOpenChange,
}: {
  item: Item;
  agent: Agent;
  /** The last row of the conversation: while it waits, the plan is shown in full. */
  latest?: boolean;
  /** This request answers to A / D (the latest pending one in the visible agent). */
  keyboard?: boolean;
  /** Feedback editor, controlled by the timeline (Shift+D). */
  reasonOpen?: boolean;
  onReasonOpenChange?: (open: boolean) => void;
}) {
  const plan = item.plan ?? "";
  const pending = item.resolution === null;
  const [busy, setBusy] = useState<string | null>(null);
  const [localReason, setLocalReason] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const feedback = usePermissionUi((s) => s.reasonDraft[item.requestId] ?? "");
  const setFeedback = (text: string) => usePermissionUi.getState().setReasonDraft(item.requestId, text);
  const identity = useIdentity(agent.provider, agent.customAgentId);
  const choices = useMemo(() => planChoices(item), [item]);
  const { keepPlanning } = choices;
  const approve = useMemo(() => primaryFirst(choices), [choices]);
  const keyed = useMemo(() => permissionKeyOptions(item), [item]);
  const showReason = reasonOpen ?? localReason;
  const docked = usePermissionUi((s) => Boolean(s.docked[item.requestId]));
  const revealed = useUi((s) => s.revealTarget?.itemId === item.id);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (revealed) setShown(true);
  }, [revealed]);
  const setShowReason = onReasonOpenChange ?? setLocalReason;

  // Keyboard approvals only act while this card is on screen.
  const cardRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = cardRef.current;
    if (!el || !keyboard || !pending) return;
    const id = item.requestId;
    const io = new IntersectionObserver(
      ([entry]) => usePermissionUi.getState().setVisible(id, entry.isIntersecting && entry.intersectionRatio > 0.25),
      { threshold: [0, 0.25, 0.5] },
    );
    io.observe(el);
    return () => {
      io.disconnect();
      usePermissionUi.getState().setVisible(id, false);
    };
  }, [keyboard, pending, item.requestId]);
  useEffect(() => {
    if (!pending) usePermissionUi.getState().clear(item.requestId);
  }, [pending, item.requestId]);

  if (!pending) {
    const { text, outcome } = planResolution(item);
    return (
      <div className="tl-card rounded-xl border border-line bg-card/50">
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded((v) => !v)}
          className="flex h-9 w-full items-center gap-2 rounded-xl px-2.5 text-left text-small hover:bg-raised/50"
        >
          <ChevronRight
            className={cn("h-3.5 w-3.5 shrink-0 text-steel transition-transform", expanded && "rotate-90")}
          />
          <ListChecks className="h-3.5 w-3.5 shrink-0 text-accent" />
          <span className="min-w-0 flex-1 truncate text-muted">{planTitle(plan)}</span>
          <span
            className={cn(
              "shrink-0 text-meta font-medium",
              outcome === "approved" ? "text-ok" : outcome === "kept_planning" ? "text-warn" : "text-steel",
            )}
          >
            {text}
          </span>
        </button>
        {expanded && (
          <div className="selectable max-h-[420px] overflow-y-auto border-t border-line px-4 py-3">
            <Markdown text={plan} />
          </div>
        )}
      </div>
    );
  }

  const answer = async (o: PermissionOption) => {
    if (busy) return;
    setBusy(o.id);
    await respondPermission(agent.id, item, o);
    setBusy(null);
  };

  const keepPlanningWithFeedback = async () => {
    const text = feedback.trim();
    if (!keepPlanning || !text || busy) return;
    setBusy(keepPlanning.id);
    // If the decline didn't go through, don't send the note as if it had.
    if (!(await respondPermission(agent.id, item, keepPlanning))) {
      setBusy(null);
      return;
    }
    try {
      await api.sendPrompt(agent.id, text);
      setFeedback("");
      setShowReason(false);
    } catch (e) {
      toast.error("Kept planning, but couldn't send your feedback", { description: errorMessage(e) });
    } finally {
      setBusy(null);
    }
  };

  // While the dock above the message box shows this plan's buttons, the card is the plan alone: in full as the
  // last row, else one line ("Review plan" in the dock opens it), so the request doesn't read as two.
  if (pending && docked && !latest && !shown && !revealed && !showReason) {
    return (
      <div className="flex h-8 items-center gap-2 px-1.5 text-small" data-permission-request={item.requestId}>
        <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md border border-warn/30 bg-warn/10 text-warn">
          <ListChecks className="h-3.5 w-3.5" />
        </span>
        <span className="min-w-0 flex-1 truncate text-muted">{planTitle(plan)}</span>
        <span className="shrink-0 text-meta font-medium text-warn">Waiting for you</span>
        <Button size="xs" variant="ghost" className="shrink-0" onClick={() => setShown(true)}>
          Show plan
        </Button>
      </div>
    );
  }

  return (
    <m.div
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.18 }}
      ref={cardRef}
      role="group"
      tabIndex={keyboard ? 0 : undefined}
      data-permission-request={item.requestId}
      aria-label={`Plan ready for approval: ${planTitle(plan)}${keyboard && keyed.allow ? `. Enter chooses ${approve[0]?.label}.` : ""}`}
      data-tone={docked ? undefined : "warn"}
      className={cn(
        "tl-card relative overflow-hidden rounded-xl border edge",
        docked ? "border-line bg-card" : "border-warn/40 bg-warn/[0.05] minimal:border-warn/30",
      )}
    >
      <div className="flex items-start gap-3 px-4 pb-3 pt-3.5">
        <span
          className={cn(
            "mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border",
            docked ? "border-line text-steel" : "border-warn/40 bg-warn/15 text-warn",
          )}
        >
          <ListChecks className="h-4 w-4" />
        </span>
        <div className="min-w-0 flex-1">
          <div className={cn("eyebrow", docked ? "text-steel" : "text-warn")}>
            {docked ? `${identity.short}'s plan` : `${identity.short} has a plan for your approval`}
          </div>
          <div className="mt-0.5 break-words text-[14px] font-medium text-fg">{planTitle(plan)}</div>
        </div>
      </div>
      <div className="selectable mx-4 mb-3 max-h-[min(460px,55vh)] overflow-y-auto rounded-xl border border-line bg-base/40 px-4 py-3">
        <Markdown text={planBody(plan)} />
      </div>
      {!docked && (
        <div className="flex flex-wrap items-center gap-2 border-t border-warn/15 bg-base/30 px-4 py-3">
          {approve.map((c, i) => (
            <Button
              key={c.option.id}
              size="sm"
              title={c.hint}
              disabled={busy !== null}
              variant={i === 0 ? "warn" : "secondary"}
              onClick={() => void answer(c.option)}
              aria-keyshortcuts={keyboard && keyed.allow?.id === c.option.id ? "A Y" : undefined}
            >
              {busy === c.option.id ? <Spinner className="h-3.5 w-3.5 text-current" /> : null}
              {c.label}
              {keyboard && keyed.allow?.id === c.option.id && (
                <Kbd className="ml-0.5 border-current/50 bg-transparent text-current">A</Kbd>
              )}
            </Button>
          ))}
          {keepPlanning && (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy !== null}
              onClick={() => void answer(keepPlanning)}
              aria-keyshortcuts={keyboard ? "D N" : undefined}
            >
              {busy === keepPlanning.id ? <Spinner className="h-3.5 w-3.5 text-current" /> : null}
              Keep planning
              {keyboard && <Kbd className="ml-0.5 border-current/50 bg-transparent text-current">D</Kbd>}
            </Button>
          )}
          {keepPlanning && !showReason && (
            <Button
              size="sm"
              variant="ghost"
              disabled={busy !== null}
              onClick={() => setShowReason(true)}
              aria-keyshortcuts={keyboard ? "Shift+D Shift+N" : undefined}
            >
              <MessageSquareX />
              Give feedback…
              {keyboard && <Kbd className="ml-0.5">⇧D</Kbd>}
            </Button>
          )}
        </div>
      )}
      {showReason && keepPlanning && !docked && (
        <form
          className="border-t border-warn/15 bg-base/40 px-4 py-3"
          onSubmit={(e) => {
            e.preventDefault();
            void keepPlanningWithFeedback();
          }}
        >
          <label htmlFor={`feedback-${item.id}`} className="mb-1.5 block text-caption font-medium text-muted">
            What should {identity.short} change in the plan?
          </label>
          <Textarea
            id={`feedback-${item.id}`}
            autoFocus
            value={feedback}
            onChange={(e) => setFeedback(e.target.value)}
            onKeyDown={(e) => {
              // Enter or Esc that ends an IME composition isn't for us (WebKit reports it as keyCode 229).
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void keepPlanningWithFeedback();
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                setShowReason(false);
              }
            }}
            placeholder="e.g. Skip the refactor for now and start with the failing test."
            className="min-h-16"
          />
          <div className="mt-2 flex items-center justify-end gap-2">
            <span className="mr-auto text-micro text-steel">
              Sends the plan back, then your note as the next message.
            </span>
            <Button size="sm" variant="ghost" type="button" onClick={() => setShowReason(false)}>
              Cancel
            </Button>
            <Button size="sm" variant="warn" type="submit" disabled={!feedback.trim() || busy !== null}>
              {busy === keepPlanning.id && <Spinner className="h-3.5 w-3.5 text-current" />}
              Keep planning & send
            </Button>
          </div>
        </form>
      )}
    </m.div>
  );
});
