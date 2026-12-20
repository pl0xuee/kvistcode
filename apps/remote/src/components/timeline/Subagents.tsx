import { memo, useState } from "react";
import { backgroundOf } from "@/lib/background";
import { cn } from "@/lib/cn";
import { costIsEquivalent, EQUIVALENT_NOTE } from "@/lib/cost";
import { devParam } from "@/lib/dev";
import { fileNames, formatCost, formatDuration, formatTokens, plural } from "@/lib/format";
import { isRunning, isSubagentNode, latestChild, type SubagentNode } from "@/lib/rows";
import { setReviewFocus } from "@/lib/reviewFocus";
import { isBackgroundLaunch, subagentChips, type InheritedConfig } from "@/lib/subagents";
import { noteUserLayoutChange } from "@/lib/scroll";
import type { TurnSummaryItem } from "@/lib/types";
import { Icon, Spinner } from "../Icon";
import { CommitSheet, commitBlocked } from "../CommitSheet";
import { ImageStrip } from "../Images";
import { Button } from "../ui";
import { MenuSheet, type MenuItem } from "../AgentMenu";
import { ReviewBadge } from "../AutoReview";
import { openPr, pushAgentBranch, useCan } from "@/lib/commands";
import { navigate } from "@/lib/router";
import { accountOf } from "@/lib/selectors";
import { useStore, type State } from "@/lib/store";
import { Markdown } from "../Markdown";
import { ToolRow } from "./Items";
import { SubagentChips } from "./SubagentChips";

const EXPAND_ALL = devParam("expand") === "1";

type Phase = "running" | "paused" | "failed" | "done";

/**
 * `running`: working now (an unfinished call of a live agent, or a background sub-agent whose
 * launch call already completed but which is still counted as running). `paused`: the call never
 * finished and the agent stopped.
 */
function phaseOf(call: SubagentNode["call"], agentLive: boolean, bgRunning: boolean): Phase {
  const unfinished = isRunning(call);
  if ((unfinished && agentLive) || bgRunning) return "running";
  if (unfinished) return "paused";
  return call.status === "failed" ? "failed" : "done";
}

const PHASE_COLOR: Record<Phase, string> = { running: "var(--accent)", paused: "var(--violet)", failed: "var(--err)", done: "var(--ok)" };

/** A long final report is clamped until asked for. */
const RESULT_CLAMP_CHARS = 360;

function Result({ text }: { text: string }) {
  const [full, setFull] = useState(false);
  const long = text.length > RESULT_CLAMP_CHARS || text.split("\n").length > 8;
  return (
    <div className="border-t border-line/70 px-3 pt-2.5 pb-1">
      <div className="mb-1 text-caption leading-4 font-semibold text-steel">Result</div>
      <div className={cn("min-w-0", long && !full && "max-h-[9.5rem] overflow-hidden [mask-image:linear-gradient(180deg,#000_70%,transparent)]")}>
        <Markdown text={text} interim />
      </div>
      {long && (
        <button
          type="button"
          onClick={() => {
            noteUserLayoutChange();
            setFull((v) => !v);
          }}
          className="press hit relative -ml-1 flex h-9 items-center px-1 text-body font-semibold text-accent"
          aria-expanded={full}
        >
          {full ? "Show less" : "Show full result"}
        </button>
      )}
    </div>
  );
}

/** A tool call that launched a sub-agent, with the sub-agent's own calls nested inside. */
export const SubagentCard = memo(function SubagentCard({
  node,
  agentLive = true,
  bgRunning,
  inherited,
  depth = 0,
}: {
  node: SubagentNode;
  /** False when the agent isn't running (stopped / interrupted): an unfinished call is paused, not spinning. */
  agentLive?: boolean;
  /** toolCallIds of background sub-agents that are still running after their launch call completed. */
  bgRunning?: ReadonlySet<string>;
  /** The main agent's model and effort, shown for the ones this sub-agent doesn't name. */
  inherited?: InheritedConfig;
  depth?: number;
}) {
  const { call } = node;
  const [open, setOpen] = useState(EXPAND_ALL);
  const [showPrompt, setShowPrompt] = useState(false);
  const background = isBackgroundLaunch(call);
  const phase = phaseOf(call, agentLive, background && call.status === "completed" && !!bgRunning?.has(call.toolCallId));
  const running = phase === "running";
  const color = PHASE_COLOR[phase];
  const result = phase === "running" || phase === "paused" ? "" : call.output.trim();
  const latest = latestChild(node);
  const kind = call.subagent?.kind?.trim();
  const description = call.subagent?.description?.trim() || call.title;
  const prompt = call.subagent?.prompt?.trim();
  // A nested sub-agent inherits from its parent sub-agent, whose values aren't known here: only named ones show.
  const chips = subagentChips(call.subagent, depth === 0 ? inherited : undefined);

  return (
    <section
      aria-label={`Sub-agent: ${description}`}
      className={cn("overflow-hidden rounded-2xl border bg-panel edge", depth > 0 && "rounded-xl")}
      style={{ borderColor: running ? "var(--border-strong)" : "var(--border)" }}
    >
      <button
        type="button"
        onClick={() => {
          noteUserLayoutChange();
          setOpen((o) => !o);
        }}
        aria-expanded={open}
        className="press-row flex w-full items-start gap-3 px-3 py-3 text-left"
      >
        <span
          className="relative mt-0.5 inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-xl"
          style={{ color, background: `color-mix(in srgb, ${color} 13%, transparent)` }}
        >
          <Icon name="bot" size={18} />
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-center gap-1.5 text-caption leading-4 font-semibold text-steel">
            <span className="shrink-0 whitespace-nowrap">Sub-agent</span>
            {kind ? <span className="truncate font-medium text-muted">· {kind}</span> : null}
          </span>
          <span className="mt-0.5 line-clamp-2 block text-copy font-medium text-fg">{description}</span>
          <SubagentChips chips={chips} className="mt-1" />
          {/* One line. The latest step is a wrapping flex item that needs ~6rem: when it can't fit beside the
              status it wraps onto a second line that is clipped, instead of showing as a stub ("· R…"). */}
          <span className="mt-1 flex h-[18px] min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 overflow-hidden text-caption leading-[18px] text-steel">
            <span className="shrink-0 whitespace-nowrap">
              {background && <span className={running ? "font-medium text-accent" : "text-steel"}>{running ? "Running in background" : "Background"} · </span>}
              <span className="tabular">{plural(node.total, "tool call")}</span>
            </span>
            {latest && (running || !open) && (
              <span className="min-w-0 flex-1 basis-24 truncate">
                <span aria-hidden>· </span>
                {latest.title}
              </span>
            )}
          </span>
        </span>
        <span className="mt-1 flex shrink-0 items-center gap-1.5">
          {running ? (
            <Spinner size={16} className="text-accent" />
          ) : phase === "paused" ? (
            <svg width={17} height={17} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" className="text-violet" role="img" aria-label="Paused">
              <circle cx="12" cy="12" r="9" />
              <path d="M10 9v6M14 9v6" />
            </svg>
          ) : phase === "failed" ? (
            <Icon name="x" size={17} strokeWidth={2.2} className="text-err" label="Failed" />
          ) : (
            <Icon name="check" size={17} strokeWidth={2.2} className="text-ok" label="Done" />
          )}
          <Icon name="chevronDown" size={16} className={cn("text-steel transition-transform duration-150", !open && "-rotate-90")} />
        </span>
      </button>
      {result && <Result text={result} />}
      {open && (
        <div className="animate-fade mt-1 border-t border-line/70">
          {prompt && (
            <div className="border-b border-line/70 px-3 py-2.5">
              <button
                type="button"
                onClick={() => {
                  noteUserLayoutChange();
                  setShowPrompt((v) => !v);
                }}
                className="press hit relative flex h-8 items-center gap-1 text-caption font-semibold text-steel"
                aria-expanded={showPrompt}
              >
                Task
                <Icon name="chevronDown" size={14} className={cn("transition-transform duration-150", !showPrompt && "-rotate-90")} />
              </button>
              <p className={cn("text-body leading-[22px] whitespace-pre-wrap text-muted", !showPrompt && "line-clamp-2")}>{prompt}</p>
            </div>
          )}
          {call.images && call.images.length > 0 && <ImageStrip images={call.images} className="px-3 pt-3" />}
          {node.children.length === 0 ? (
            <p className="px-3 py-3 text-body text-steel">{running ? "Getting started…" : phase === "paused" ? "Paused." : "No tool calls."}</p>
          ) : (
            <div className="divide-y divide-line/60">
              {node.children.map((c) =>
                isSubagentNode(c) ? (
                  <div key={c.call.id} className="p-2 pl-3">
                    <SubagentCard node={c} agentLive={agentLive} bgRunning={bgRunning} inherited={inherited} depth={depth + 1} />
                  </div>
                ) : (
                  <ToolRow key={c.id} item={c} agentLive={agentLive} />
                ),
              )}
            </div>
          )}
        </div>
      )}
    </section>
  );
});

/** The review card shown when a turn finishes. */
export const TurnSummaryCard = memo(function TurnSummaryCard({ item, latest = false }: { item: TurnSummaryItem; latest?: boolean }) {
  const [costNote, setCostNote] = useState(false);
  // Only the owner can open a review; a share link shows the names only.
  const owner = useStore((st) => st.session?.scope === "owner");
  // The turn ended, but a workflow it launched still runs (only the newest card says so).
  const workflowRunning = useStore((st) => {
    const a = latest ? st.agents[item.agentId] : undefined;
    return !!a && backgroundOf(a, st.background[a.id]).workflows > 0;
  });
  const autoReview = useStore((st) => (latest ? st.agents[item.agentId]?.autoReviewState : null));
  const equivalent = useStore((st) => {
    const a = st.agents[item.agentId];
    return !!a && costIsEquivalent(a, accountOf(st.accounts, a));
  });
  const files = item.files ?? [];
  // With "Review & commit" under it, the file line is a summary, not a second button to the same place.
  const withActions = useStore((st) => latest && files.length > 0 && hasSummaryActions(st, item.agentId));
  const stats: { label: string; value: string; note?: boolean }[] = [];
  if (item.commands > 0) stats.push({ label: item.commands === 1 ? "Command" : "Commands", value: String(item.commands) });
  if (item.toolCalls > 0) stats.push({ label: item.toolCalls === 1 ? "Tool call" : "Tool calls", value: String(item.toolCalls) });
  if (item.costUsd > 0) stats.push({ label: "Cost", value: formatCost(item.costUsd), note: equivalent });
  if (item.tokens > 0) stats.push({ label: "Tokens", value: formatTokens(item.tokens) });
  const duration = formatDuration(item.durationMs);
  const review = () => {
    if (files.length === 1) setReviewFocus(item.agentId, files[0]);
    navigate({ name: "review", agentId: item.agentId });
  };
  const fileLine = (
    <>
      <Icon name="file" size={16} className="shrink-0 text-steel" />
      <span className="min-w-0 flex-1">
        <span className="block text-copy leading-5 text-fg">{plural(files.length, "file")} changed</span>
        <span className="block truncate font-mono text-caption leading-4 text-steel">{fileNames(files)}</span>
      </span>
    </>
  );

  return (
    <section aria-label="Turn summary" className="overflow-hidden rounded-2xl border border-ok/25 bg-panel edge">
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 px-4 pt-3 pb-2">
        <span className="inline-flex h-6 w-6 items-center justify-center rounded-full bg-ok/90 text-(--bg-0)">
          <Icon name="check" size={14} strokeWidth={3} />
        </span>
        <span className="text-copy leading-6 font-semibold text-fg">Done</span>
        {duration && <span className="text-body leading-6 whitespace-nowrap text-steel tabular">in {duration}</span>}
        {workflowRunning && (
          <span className="inline-flex h-6 items-center gap-1.5 rounded-md border border-accent/30 bg-accent/10 px-2 text-caption font-medium text-accent">
            <span aria-hidden className="h-1.5 w-1.5 rounded-full bg-accent" />
            Workflow still running
          </span>
        )}
        <ReviewBadge state={autoReview} className="ml-auto" />
      </div>
      {files.length > 0 && (
        <div className="px-4 pb-2">
          {owner && !withActions ? (
            <button
              type="button"
              onClick={review}
              aria-label={`${plural(files.length, "file")} changed. Review changes`}
              className="press flex min-h-12 w-full items-center gap-3 rounded-xl border border-line bg-card px-3 py-1.5 text-left"
            >
              {fileLine}
              <Icon name="chevronRight" size={16} className="shrink-0 text-steel" />
            </button>
          ) : (
            <div className="flex items-center gap-3 px-1 py-1">{fileLine}</div>
          )}
        </div>
      )}
      {withActions && <SummaryActions agentId={item.agentId} onReview={review} />}
      {stats.length > 0 && (
        <dl className="mt-1 grid border-t border-line/70" style={{ gridTemplateColumns: `repeat(${stats.length}, minmax(0, 1fr))` }}>
          {stats.map((s, i) => (
            <div key={s.label} className={cn("relative px-1.5 py-2.5 text-center", i > 0 && "border-l border-line/70")}>
              <dt className="truncate text-micro leading-4 text-steel">{s.label}</dt>
              <dd className="flex items-center justify-center gap-1 text-copy leading-5 font-semibold text-fg tabular">
                {s.value}
                {s.note && (
                  <button
                    type="button"
                    aria-expanded={costNote}
                    aria-label="About this cost"
                    onClick={() => {
                      noteUserLayoutChange();
                      setCostNote((v) => !v);
                    }}
                    // The whole cell is the target; the icon only marks it.
                    className="inline-flex text-steel after:absolute after:inset-0"
                  >
                    <Icon name="info" size={13} />
                  </button>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {costNote && <p className="border-t border-line/70 px-4 py-1.5 text-center text-caption leading-4 text-steel">Cost is {EQUIVALENT_NOTE}.</p>}
    </section>
  );
});

/** Whether the latest "Done" card shows its next step (see SummaryActions). */
function hasSummaryActions(st: State, agentId: string): boolean {
  if (st.session?.scope !== "owner" || !st.agents[agentId]) return false;
  const pr = st.prs[agentId];
  return !(pr?.state === "ok" && pr.pr?.state === "merged");
}

/**
 * The latest "Done" card's next step (owner only): one main action, the rest in a menu. Nothing once the
 * PR merged (the work landed). Push and Open pull request only where the server runs them (lib/commands).
 */
function SummaryActions({ agentId, onReview }: { agentId: string; onReview: () => void }) {
  const agent = useStore((st) => st.agents[agentId]);
  const pr = useStore((st) => st.prs[agentId]);
  const busy = useStore((st) => st.busy);
  const canPush = useCan("push_agent_branch");
  const canOpenPr = useCan("create_pr");
  const [sheet, setSheet] = useState<"commit" | "ship" | null>(null);
  const [menu, setMenu] = useState(false);
  if (!agent) return null;
  const blocked = commitBlocked(agent);
  const branch = !!agent.worktree && !!agent.branch;
  const items: MenuItem[] = [
    { label: "Commit…", icon: "check", disabled: !!blocked, run: () => setSheet("commit") },
    ...(agent.worktree ? [{ label: "Commit & merge…", icon: "branch" as const, disabled: !!blocked, run: () => setSheet("ship") }] : []),
    ...(branch && canPush ? [{ label: "Push branch", hint: agent.branch ?? undefined, icon: "arrowUp" as const, disabled: !!blocked, run: () => pushAgentBranch(agent) }] : []),
    ...(branch && canOpenPr && pr?.state === "none" ? [{ label: "Open a pull request", hint: "Pushes the branch first", icon: "arrowUpRight" as const, disabled: !!blocked, run: () => openPr(agent) }] : []),
  ];
  const working = !!busy[`push:${agentId}`] || !!busy[`pr-open:${agentId}`];
  return (
    <div className="flex gap-2 px-4 pt-1 pb-3">
      <Button size="md" variant="primary" className="flex-1" onClick={onReview}>
        Review & commit
      </Button>
      <Button size="md" variant="secondary" icon={working ? undefined : "more"} loading={working} aria-label="More actions" aria-haspopup="dialog" onClick={() => setMenu(true)} />
      <MenuSheet open={menu} onClose={() => setMenu(false)} title={agent.title} description={blocked ?? undefined} items={items} />
      <CommitSheet agent={agent} mode={sheet} onClose={() => setSheet(null)} />
    </div>
  );
}
