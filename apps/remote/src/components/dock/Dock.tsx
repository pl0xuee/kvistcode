import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { planChoices, planTitle } from "@shared/planApproval";
import { BudgetHoldCard } from "@/components/dock/BudgetHoldCard";
import { DenyReasonSheet } from "@/components/DenyReasonSheet";
import { Icon } from "@/components/Icon";
import { OptionsSheet } from "@/components/OptionsSheet";
import { QuestionSheet, QuickAnswer } from "@/components/QuickAnswer";
import { Sheet } from "@/components/Sheet";
import { PlanApprovalCard } from "@/components/timeline/PlanApproval";
import { SubagentList } from "@/components/timeline/LiveStatus";
import { PlanCard } from "@/components/timeline/Items";
import { Button } from "@/components/ui";
import { cn } from "@/lib/cn";
import { respondToPermission, resumeAgent, retryAgent } from "@/lib/controller";
import {
  dockBlock,
  dockNeed,
  dockShown,
  latestPlan,
  lingerStarts,
  planIsLive,
  planPhase,
  planProgress,
  PLAN_LINGER_MS,
  questionHeadline,
  resetClause,
  withoutReset,
  subagentHeadline,
  swapHeld,
  type DockBlock,
  type DockShown,
} from "@/lib/dock";
import { cancelLimitResume, useCan } from "@/lib/commands";
import { useNow } from "@/lib/hooks";
import { allowOnce, confirmOption, isBusy, isResumable, primaryAllow, primaryReject, rejectOnce } from "@/lib/meta";
import { continuesLabel, WAITING_TITLE } from "@/lib/resumes";
import { permissionIndex } from "@/lib/selectors";
import { useStore } from "@/lib/store";
import { useInheritedConfig, useRunningSubagentList } from "@/lib/subagents";
import { formatElapsed } from "@/lib/thinking";
import type { Agent, PermissionItem, QuestionItem, TimelineItem } from "@/lib/types";
import { switchableAccounts } from "@/screens/AgentControls";
import { hw } from "@/lib/host";
import { useDesk } from "@/lib/wide";

type Sheets = null | "options" | "reason" | "plan" | "question" | "chip-plan" | "chip-subagents";

/**
 * The pinned dock above the composer: what the agent waits on (approval, plan approval, question) or why it
 * is blocked (usage limit, error, interrupted), then one row of chips for the plan's progress and the
 * running sub-agents. Everything is a large tap target; details open in sheets so the dock never grows
 * past what a phone with the keyboard up can spare.
 */
export const Dock = memo(function Dock({ agent, onSwitchAccount }: { agent: Agent; onSwitchAccount: () => void }) {
  const pending = useStore((s) => permissionIndex(s.permissions).get(agent.id));
  const resolving = useStore((s) => s.resolving);
  // All server-pending requests (including ones currently in flight, so open sheets stay mounted on retry).
  const serverNeed = useMemo(() => dockNeed(pending), [pending]);
  const need = useMemo(() => dockNeed(pending?.filter((p) => !resolving[p.requestId])), [pending, resolving]);
  // The next request takes the answered one's place, buttons under the same finger: a double tap answers only the first.
  const shown = useRef<DockShown>({ id: null, swappedAt: null });
  shown.current = dockShown(shown.current, need?.item.requestId ?? null, Date.now());
  const held = useCallback(() => swapHeld(shown.current, Date.now()), []);
  // Held at a limit: it waits for you like a request does, and nothing else is wrong with it.
  const hold = need ? null : (agent.budgetHold ?? null);
  const block = need || hold ? null : dockBlock(agent);
  const [sheet, setSheet] = useState<Sheets>(null);
  // The sheet for a request closes by itself once the server actually removes that request
  // (not merely when `resolving` starts, so a failed submit keeps the user's typed text).
  const serverNeedId = serverNeed?.item.requestId ?? null;
  useEffect(() => {
    setSheet((cur) => (cur === "options" || cur === "reason" || cur === "plan" || cur === "question" ? null : cur));
  }, [serverNeedId]);
  const sheetNeed = need ?? serverNeed;

  return (
    <div className="mx-auto w-full max-w-[860px] px-safe">
      {need && <NeedCard agent={agent} need={need} held={held} onSheet={setSheet} />}
      {hold && <BudgetHoldCard agent={agent} hold={hold} />}
      {block && <BlockedCard agent={agent} block={block} onSwitchAccount={onSwitchAccount} />}
      <Chips agent={agent} sheet={sheet} onSheet={setSheet} quiet={!!need} />
      {sheetNeed && sheetNeed.kind !== "question" && (
        <>
          <OptionsSheet
            entry={sheet === "options" ? { agent, item: sheetNeed.item as PermissionItem } : null}
            onClose={() => setSheet(null)}
            onDenyWithReason={() => setSheet("reason")}
          />
          <DenyReasonSheet item={sheet === "reason" ? (sheetNeed.item as PermissionItem) : null} onClose={() => setSheet(null)} />
        </>
      )}
      {sheetNeed?.kind === "plan" && <PlanSheet item={sheet === "plan" ? (sheetNeed.item as PermissionItem) : null} onClose={() => setSheet(null)} />}
      {sheetNeed?.kind === "question" && (
        <QuestionSheet
          item={sheet === "question" ? (sheetNeed.item as QuestionItem) : null}
          onClose={() => setSheet(null)}
          title={agent.title}
        />
      )}
    </div>
  );
});

function PlanSheet({ item, onClose }: { item: PermissionItem | null; onClose: () => void }) {
  const [shown, setShown] = useState(item);
  useEffect(() => {
    if (item) setShown(item);
  }, [item]);
  const it = item ?? shown;
  return (
    <Sheet open={!!item} onClose={onClose} title="Plan" description={it ? planTitle(it.plan ?? "") : undefined}>
      {it && <PlanApprovalCard item={it} readOnly={false} inSheet />}
    </Sheet>
  );
}

const CARD =
  "mt-2 overflow-hidden rounded-2xl border border-warn/45 bg-card shadow-[0_0_0_1px_color-mix(in_srgb,var(--warn)_12%,transparent),0_14px_36px_-18px_color-mix(in_srgb,var(--warn)_50%,transparent)] edge";

function CardHeader({
  icon,
  label,
  title,
  mono,
  sub,
  aside,
}: {
  icon: "shield" | "bookText" | "circleHelp" | "gauge" | "alertCircle" | "play";
  label: string;
  title?: string;
  mono?: boolean;
  sub?: string | null;
  aside?: React.ReactNode;
}) {
  return (
    <div className="flex items-start gap-3 px-3.5 pt-3 pb-2.5 short:min-w-0 short:flex-1 short:py-2">
      <span className="mt-px inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-warn/40 bg-warn/15 text-warn">
        <Icon name={icon} size={17} />
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-body leading-4 font-semibold text-warn">{label}</p>
        {title && (
          <p
            className={cn(
              "mt-0.5 line-clamp-2 text-copy font-medium break-words text-fg short:[-webkit-line-clamp:1]",
              mono && "font-mono text-body",
            )}
          >
            {title}
          </p>
        )}
        {sub && <p className="mt-0.5 truncate font-mono text-caption text-steel">{sub}</p>}
      </div>
      {aside}
    </div>
  );
}

function NeedCard({
  agent,
  need,
  held,
  onSheet,
}: {
  agent: Agent;
  need: NonNullable<ReturnType<typeof dockNeed>>;
  /** True for a moment after this request took another's place: answers are ignored. */
  held: () => boolean;
  onSheet: (s: Sheets) => void;
}) {
  const more = need.more > 0 ? ` · +${need.more}` : "";
  if (need.kind === "question") {
    const item = need.item as QuestionItem;
    return (
      <section aria-label="Question waiting for your answer" aria-live="polite" className={CARD}>
        <CardHeader icon="circleHelp" label={`Question${more}`} title={questionHeadline(item)} />
        <div className="px-3.5 pb-3">
          <QuickAnswer item={item} held={held} onOpenForm={() => onSheet("question")} />
        </div>
      </section>
    );
  }
  const item = need.item as PermissionItem;
  if (need.kind === "plan") return <PlanNeed agent={agent} item={item} label={`Plan to approve${more}`} held={held} onSheet={onSheet} />;
  return <PermissionNeed agent={agent} item={item} label={`Needs approval${more}`} held={held} onSheet={onSheet} />;
}

function DetailsButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={label}
      className="press -mr-1.5 inline-flex h-11 shrink-0 items-center gap-0.5 rounded-xl pr-1 pl-2.5 text-body font-medium text-muted active:text-fg"
    >
      Details
      <Icon name="chevronRight" size={16} />
    </button>
  );
}

function PermissionNeed({
  agent,
  item,
  label,
  held,
  onSheet,
}: {
  agent: Agent;
  item: PermissionItem;
  label: string;
  held: () => boolean;
  onSheet: (s: Sheets) => void;
}) {
  // The big pair reads Deny / Allow like everywhere else; the agent's own option names are under "Details".
  const allow = allowOnce(item) ?? primaryAllow(item);
  const reject = rejectOnce(item) ?? primaryReject(item);
  const respond = async (o: NonNullable<typeof allow>) => {
    if (held()) return;
    if (await confirmOption(o)) void respondToPermission(agent.id, item.requestId, o.id);
  };
  if (useDesk()) return <DeskPermissionNeed item={item} label={label} allow={allow} reject={reject} respond={respond} onSheet={onSheet} />;
  return (
    // On a phone on its side the request and its two buttons share one row, so the conversation keeps the screen.
    <section aria-label="Approval needed" aria-live="polite" className={cn(CARD, "short:flex short:items-center")}>
      <CardHeader
        icon="shield"
        label={label}
        title={item.title}
        mono={item.toolKind === "execute"}
        sub={item.command && item.command !== item.title ? `$ ${item.command.split("\n")[0]}` : null}
        aside={<DetailsButton label="Show the full request and every option" onClick={() => onSheet("options")} />}
      />
      <div className="button-row px-3.5 pb-3 short:w-[min(320px,45%)] short:shrink-0 short:py-2 short:pl-0">
        <Button
          size="lg"
          variant="danger"
          className="short:h-11"
          icon="x"
          disabled={!reject}
          aria-label={reject ? `Deny: ${reject.name}` : "Deny"}
          onClick={() => reject && void respond(reject)}
        >
          Deny
        </Button>
        <Button
          size="lg"
          variant="primary"
          icon="check"
          className="short:h-11"
          disabled={!allow}
          aria-label={allow ? `Allow: ${allow.name}` : "Allow"}
          onClick={() => allow && void respond(allow)}
        >
          Allow
        </Button>
      </div>
    </section>
  );
}

type Option = NonNullable<ReturnType<typeof allowOnce>>;

/** Keys for the open request, as on the desktop app; never while typing. */
function useDeskKeys(keys: Record<string, (() => void) | null>) {
  const ref = useRef(keys);
  ref.current = keys;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || e.repeat) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      // Not while moving around the agent list, the title bar or a results list.
      if (t?.closest?.("aside, .desk-titlebar, [role=listbox], [role=menu]")) return;
      if (document.querySelector("[role=dialog]")) return;
      const run = ref.current[(e.shiftKey ? "shift+" : "") + e.key.toLowerCase()];
      if (!run) return;
      e.preventDefault();
      run();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

function Kbd({ children }: { children: React.ReactNode }) {
  return <kbd className="ml-1.5 inline-flex h-[18px] min-w-[18px] items-center justify-center rounded border border-current/30 px-1 font-sans text-micro opacity-80">{children}</kbd>;
}

/** The desktop app's approval bar: the request, then one row of labelled choices with their keys. */
function DeskPermissionNeed({
  item,
  label,
  allow,
  reject,
  respond,
  onSheet,
}: {
  item: PermissionItem;
  label: string;
  allow: Option | null;
  reject: Option | null;
  respond: (o: Option) => Promise<void>;
  onSheet: (s: Sheets) => void;
}) {
  const rawAlways = item.options.find((o) => o.kind === "allow_always") ?? null;
  const always = rawAlways && rawAlways !== allow ? rawAlways : null;
  useDeskKeys({
    a: allow ? () => void respond(allow) : null,
    "shift+a": always ? () => void respond(always) : null,
    d: reject ? () => void respond(reject) : null,
  });
  const btn = "inline-flex h-8 shrink-0 items-center rounded-lg border px-3 text-caption font-medium disabled:opacity-40";
  return (
    <section aria-label="Approval needed" aria-live="polite" className={cn(CARD, "rounded-2xl")}>
      <div className="flex items-start gap-3 px-4 pt-3 pb-2.5">
        <span className="mt-px inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-warn/40 bg-warn/15 text-warn">
          <Icon name="shield" size={15} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-caption leading-4 font-semibold text-warn">{label}</p>
          <p className={cn("mt-0.5 line-clamp-2 text-body font-medium break-words text-fg", item.toolKind === "execute" && "font-mono text-caption")}>
            {item.title}
          </p>
          {item.command && item.command !== item.title && <p className="mt-0.5 truncate font-mono text-caption text-steel">❯ {item.command.split("\n")[0]}</p>}
        </div>
        <button
          type="button"
          onClick={() => onSheet("options")}
          aria-label="Show the full request and every option"
          className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-caption text-muted hover:bg-raised hover:text-fg"
        >
          Details
          <Icon name="chevronRight" size={14} />
        </button>
      </div>
      <div className="flex flex-wrap items-center gap-2 border-t border-line/60 bg-base/30 px-4 py-2.5">
        <button
          type="button"
          disabled={!allow}
          aria-label={allow ? `Allow: ${allow.name}` : "Allow"}
          onClick={() => allow && void respond(allow)}
          // The main choice: the one solid button in the row.
          className={cn(btn, "border-warn bg-warn font-semibold text-warn-fg hover:brightness-110")}
        >
          {allow && allow.kind !== "allow_once" ? allow.name : "Allow once"}
          <Kbd>A</Kbd>
        </button>
        {always && (
          <button type="button" onClick={() => void respond(always)} className={cn(btn, "max-w-[18rem] border-line-strong bg-card text-fg hover:bg-raised")}>
            <span className="truncate">{always.name}</span>
            <Kbd>⇧A</Kbd>
          </button>
        )}
        <span className="flex-1" />
        <button
          type="button"
          disabled={!reject}
          aria-label={reject ? `Deny: ${reject.name}` : "Deny"}
          onClick={() => reject && void respond(reject)}
          className={cn(btn, "border-err/40 bg-err/10 text-err hover:bg-err/15")}
        >
          Deny
          <Kbd>D</Kbd>
        </button>
        {reject && (
          <button type="button" onClick={() => onSheet("reason")} className={cn(btn, "border-transparent text-muted hover:bg-raised hover:text-fg")}>
            <Icon name="pencil" size={13} className="mr-1.5" />
            Deny with reason…
          </button>
        )}
      </div>
    </section>
  );
}

function PlanNeed({ agent, item, label, held, onSheet }: { agent: Agent; item: PermissionItem; label: string; held: () => boolean; onSheet: (s: Sheets) => void }) {
  // The desktop's first choice too: approve and review each edit, which switches no mode for you.
  const { primary: first, keepPlanning } = planChoices(item);
  const respond = (id: string) => {
    if (!held()) void respondToPermission(agent.id, item.requestId, id);
  };
  return (
    <section aria-label="Plan waiting for your approval" aria-live="polite" className={cn(CARD, "short:flex short:items-center")}>
      <CardHeader
        icon="bookText"
        label={label}
        title={planTitle(item.plan ?? "")}
        aside={<DetailsButton label="Read the whole plan" onClick={() => onSheet("plan")} />}
      />
      <div className="space-y-2 px-3.5 pb-3 short:flex short:w-[min(440px,55%)] short:shrink-0 short:gap-2 short:space-y-0 short:py-2 short:pl-0">
        {first && (
          <Button
            size="lg"
            variant="primary"
            icon="check"
            className="w-full short:h-11 short:w-auto short:flex-1"
            aria-label={`${first.label}`}
            onClick={() => respond(first.option.id)}
          >
            <span className="truncate">{first.label}</span>
          </Button>
        )}
        <div className="grid grid-cols-2 gap-2 short:contents">
          {keepPlanning && (
            <Button size="md" variant="danger" onClick={() => respond(keepPlanning.id)}>
              Keep planning
            </Button>
          )}
          {/* Below 375px the label alone fits half the width. */}
          <Button
            size="md"
            variant="outline"
            icon="pencil"
            className={cn("max-[374px]:[&>svg]:hidden", !keepPlanning && "col-span-2")}
            onClick={() => onSheet("plan")}
          >
            More choices
          </Button>
        </div>
      </div>
    </section>
  );
}

const lastErrorNotice = (items: readonly TimelineItem[] | undefined): string | null => {
  if (!items) return null;
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === "notice" && it.level === "error") return it.text;
    if (it.kind === "user_message") return null;
  }
  return null;
};

function BlockedCard({ agent, block, onSwitchAccount }: { agent: Agent; block: DockBlock; onSwitchAccount: () => void }) {
  const accounts = useStore((s) => s.accounts);
  const notice = useStore((s) => lastErrorNotice(s.timelines[agent.id]?.items));
  const resuming = useStore((s) => !!s.busy[`resume:${agent.id}`]);
  const canSwitch = switchableAccounts(agent, accounts).length > 1;
  const resumable = isResumable(agent.status);
  const canCancel = useCan("cancel_limit_resume");
  const cancelling = useStore((s) => !!s.busy[`limit-cancel:${agent.id}`]);
  const now = useNow();
  const kind = block.kind;
  // Kvistcode continues it by itself at the reset: say when, and offer only what changes that.
  const continues = kind === "usage_limit" ? continuesLabel(agent, now) : null;
  const tone = kind === "error" ? "err" : kind === "usage_limit" ? "warn" : "steel";
  const color = tone === "err" ? "var(--err)" : tone === "warn" ? "var(--warn)" : kind === "interrupted" ? "var(--violet)" : "var(--steel)";
  // The provider's own words name the reset time only when Kvistcode doesn't know it.
  const reset = kind === "usage_limit" ? (continues ?? resetClause(notice)) : null;
  const detail = continues
    ? canSwitch
      ? "Or switch accounts to keep going now; the conversation comes along."
      : "Nothing to do until then."
    : kind === "usage_limit"
      ? notice || (canSwitch ? "Switch accounts to keep going; the conversation comes along." : "Try again after the limit resets.")
      : kind === "error"
        ? notice || "Retry to carry on where it left off."
        : kind === "conflict"
          ? hw("Resolve it in Kvistcode on your computer.")
          : "Resume to continue the session.";
  return (
    <section
      aria-label={block.title}
      role="status"
      className="mt-2 rounded-2xl border p-3 pl-3.5 short:flex short:items-center short:gap-3 short:py-2"
      style={{ borderColor: `color-mix(in srgb, ${color} 32%, var(--border))`, background: `color-mix(in srgb, ${color} 8%, var(--bg-1))` }}
    >
      <div className="flex items-start gap-3 short:min-w-0 short:flex-1">
        <span className="mt-0.5 shrink-0" style={{ color }}>
          <Icon name={kind === "usage_limit" ? "gauge" : kind === "error" ? "alertCircle" : "info"} size={20} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-copy font-semibold text-fg">{continues ? WAITING_TITLE : block.title}</p>
          {reset && <p className="mt-0.5 text-body font-medium text-warn">{reset}</p>}
          <p className="mt-0.5 line-clamp-2 text-body break-words text-muted">
            {!continues && reset && notice ? withoutReset(notice) || detail : detail}
          </p>
        </div>
      </div>
      {kind !== "conflict" && (!continues || canSwitch || canCancel) && (
        <div className="button-row mt-2.5 short:mt-0 short:w-[min(360px,50%)] short:shrink-0">
          {kind === "usage_limit" && canSwitch && (
            <Button size="md" variant="primary" icon="user" onClick={onSwitchAccount}>
              Switch account
            </Button>
          )}
          {continues && canCancel && (
            <Button size="md" variant="secondary" loading={cancelling} onClick={() => void cancelLimitResume(agent.id)}>
              Don't resume
            </Button>
          )}
          {!continues && (kind === "usage_limit" || kind === "error") && (
            <Button
              size="md"
              variant={kind === "error" || !canSwitch ? "primary" : "secondary"}
              icon="refresh"
              onClick={() => void (agent.running ? retryAgent(agent.id) : resumeAgent(agent.id))}
              loading={resuming}
            >
              {agent.running ? "Retry" : "Resume"}
            </Button>
          )}
          {kind === "error" && canSwitch && !agent.rateLimited && (
            <Button size="md" variant="secondary" icon="user" onClick={onSwitchAccount}>
              Switch
            </Button>
          )}
          {(kind === "interrupted" || kind === "stopped") && resumable && (
            <Button
              size="md"
              variant="primary"
              icon="play"
              loading={resuming}
              onClick={() => void resumeAgent(agent.id)}
            >
              Resume
            </Button>
          )}
        </div>
      )}
    </section>
  );
}

// ---------------------------------------------------------------------------
// Chips: plan progress and running sub-agents

const CHIP =
  "press-row relative flex h-[56px] pb-1.5 min-w-0 flex-1 basis-0 items-center gap-2.5 rounded-2xl border border-line bg-card px-3 text-left edge";

function Chips({ agent, sheet, onSheet, quiet }: { agent: Agent; sheet: Sheets; onSheet: (s: Sheets) => void; /** A request is docked: the plan waits. */ quiet: boolean }) {
  const plan = useStore((s) => latestPlan(s.timelines[agent.id]?.items));
  const progress = useMemo(() => planProgress(plan), [plan]);
  const busy = isBusy(agent.status);
  const live = useStore((s) => planIsLive(s.timelines[agent.id]?.items));
  // A plan that just finished stays for a few seconds, so its last tick is seen before it folds away.
  const [lingering, setLingering] = useState(false);
  const phase = planPhase(progress, { live, busy, lingering });
  const wasActive = useRef(phase === "active");
  useEffect(() => {
    const starts = lingerStarts(wasActive.current, phase, progress);
    wasActive.current = phase === "active";
    if (starts) setLingering(true);
    else if (!progress?.complete) setLingering(false);
  }, [phase, progress]);
  useEffect(() => {
    if (!lingering) return;
    const t = setTimeout(() => setLingering(false), PLAN_LINGER_MS);
    return () => clearTimeout(t);
  }, [lingering]);
  // While a request waits in the dock the plan isn't moving, and the screen is better spent on the conversation.
  const showPlan = phase !== null && !quiet;

  const running = useRunningSubagentList(agent.id);
  const showSubs = running.length > 0 && busy;
  if (!showPlan && !showSubs) return null;

  return (
    <>
      <div className="dock-chips mt-2 gap-2">
        {showPlan && progress && (
          <button
            type="button"
            className={CHIP}
            onClick={() => onSheet("chip-plan")}
          >
            <span className="min-w-0 flex-1">
              <span className="flex items-baseline gap-1.5 text-body font-semibold text-fg">
                Plan
                <span className={cn("font-medium tabular", progress.complete ? "text-ok" : "text-muted")}>
                  {progress.complete ? "complete" : `${progress.done} of ${progress.total}`}
                </span>
              </span>
              <span className="mt-0.5 block truncate text-caption text-steel">
                {progress.complete ? "All steps done" : (progress.current ?? "Working through the steps")}
              </span>
            </span>
            <span className="absolute inset-x-3.5 bottom-1.5 h-[3px] overflow-hidden rounded-full bg-raised" aria-hidden>
              <span
                className="block h-full w-full origin-left rounded-full bg-ok transition-transform duration-200"
                style={{ transform: `scaleX(${progress.done / progress.total})` }}
              />
            </span>
          </button>
        )}
        {showSubs && <SubagentChip running={running} onOpen={() => onSheet("chip-subagents")} />}
      </div>
      <PlanChipSheet agentId={agent.id} open={sheet === "chip-plan" && showPlan} onClose={() => onSheet(null)} />
      <SubagentsSheet agent={agent} running={running} open={sheet === "chip-subagents" && showSubs} onClose={() => onSheet(null)} />
    </>
  );
}

function SubagentChip({ running, onOpen }: { running: ReturnType<typeof useRunningSubagentList>; onOpen: () => void }) {
  // One tick a second while this is on screen (and the page is visible): the timer is the point of the chip.
  const now = useNow(1000);
  const since = Math.min(...running.map((r) => r.startedAt));
  const step = [...running].reverse().find((r) => r.step)?.step ?? null;
  return (
    <button
      type="button"
      className={CHIP}
      onClick={onOpen}
    >
      <span className="min-w-0 flex-1">
        <span className="flex items-baseline gap-1.5 text-body font-semibold text-fg">
          <span className="min-w-0 truncate">{subagentHeadline(running)}</span>
          <span className="shrink-0 font-medium text-accent tabular">{formatElapsed(Math.max(0, now - since))}</span>
        </span>
        <span className="mt-0.5 block truncate text-caption text-steel">{step ?? "Working…"}</span>
      </span>
      <Icon name="chevronRight" size={16} className="shrink-0 text-steel" />
    </button>
  );
}

function PlanChipSheet({ agentId, open, onClose }: { agentId: string; open: boolean; onClose: () => void }) {
  const plan = useStore((s) => latestPlan(s.timelines[agentId]?.items));
  return (
    <Sheet open={open && !!plan} onClose={onClose} title="Plan" description="What the agent is working through">
      {plan && <PlanCard item={plan} />}
    </Sheet>
  );
}

function SubagentsSheet({
  agent,
  running,
  open,
  onClose,
}: {
  agent: Agent;
  running: ReturnType<typeof useRunningSubagentList>;
  open: boolean;
  onClose: () => void;
}) {
  const now = useNow(1000);
  const inherited = useInheritedConfig(agent);
  return (
    <Sheet open={open && running.length > 0} onClose={onClose} title="Sub-agents" description={`${subagentHeadline(running)} working`}>
      <SubagentList running={running} now={now} inherited={inherited} />
    </Sheet>
  );
}
