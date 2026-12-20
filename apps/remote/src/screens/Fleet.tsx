import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ReviewBadge } from "@/components/AutoReview";
import { AccountDot, ProviderBadge, StatusText } from "@/components/Identity";
import { AppMark, Icon } from "@/components/Icon";
import { Sheet } from "@/components/Sheet";
import { ConnectionPill, TopBar } from "@/components/TopBar";
import { Button, IconButton } from "@/components/ui";
import { backgroundActive, backgroundOf, statusWith } from "@/lib/background";
import { holdLabel } from "@/lib/budgetHold";
import { cn } from "@/lib/cn";
import { retryState, stopAgent, unpair } from "@/lib/controller";
import { confirmAction } from "@/lib/confirm";
import { devParam } from "@/lib/dev";
import { plainPreview, plural, relativeTime, relativeTimeLong } from "@/lib/format";
import { useNow } from "@/lib/hooks";
import { agentIdentity, safeColor } from "@/lib/meta";
import { navigate, useRoute } from "@/lib/router";
import { accountOf, filterAgents, isUsageLimited, pendingKindOf, permissionIndex, USAGE_LIMIT_LABEL, useAgentPending, useBackground, useTriage } from "@/lib/selectors";
import { resumesLabel } from "@/lib/resumes";
import { storage } from "@/lib/storage";
import { stopAllBody, stoppable } from "@/lib/stopAll";
import { arrange, sectionFoldKey, sectionSummary } from "@/lib/projectLayout";
import { groupByProject, needsYouLabel, projectSummary, type NeedsReason, type ProjectGroup, type TriageEntry } from "@/lib/triage";
import { useStore } from "@/lib/store";
import type { Agent, ProjectSection as LayoutSection } from "@/lib/types";
import { AgentRowMenu, ProjectMenu } from "@/components/AgentMenu";
import { ConversationSearch } from "@/components/ConversationSearch";
import { InstallTip, installTipApplies } from "@/components/InstallTip";
import { ResponseStyleRow } from "@/components/ResponseStyleRow";
import { AppearanceRow } from "@/components/AppearanceRow";
import { ServerUpdateRow } from "@/components/ServerUpdateRow";
import { CertificateRow } from "@/components/CertificateRow";
import { DevicesSection } from "@/components/DevicesSection";
import { useCan } from "@/lib/commands";
import { EmptyState, ErrorState } from "./States";
import { hw, isHeadless, WEB_UI_KEY } from "@/lib/host";

/** Fleet scroll position, restored when coming back from an agent. */
let savedScroll = 0;
/** What was typed in the search box, so Back from a result returns to the same list. */
let savedQuery = "";

/**
 * The agent list. `rail`: the left column of the wide layout, which scrolls on its own (the page's
 * scroll belongs to the screen on the right) and keeps New agent at its foot.
 */
export function Fleet({ rail = false }: { rail?: boolean }) {
  const agents = useStore((s) => s.agents);
  const stateStatus = useStore((s) => s.stateStatus);
  const stateError = useStore((s) => s.stateError);
  const triage = useTriage();
  const now = useNow();
  const [collapsed, setCollapsed] = useState(loadCollapsed);
  const toggleProject = (path: string) =>
    setCollapsed((cur) => {
      const next = new Set(cur);
      if (!next.delete(path)) next.add(path);
      storage.set(COLLAPSED_KEY, JSON.stringify([...next]));
      return next;
    });
  const [showArchived, setShowArchived] = useState(false);
  const [settings, setSettings] = useState(devParam("sheet") === "settings");
  const owner = useStore((s) => s.session?.scope === "owner");
  const offline = useStore((s) => s.connection === "offline");

  const list = useMemo(() => Object.values(agents), [agents]);
  const [query, setQuery] = useState(savedQuery);
  const searchRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    savedQuery = query;
  }, [query]);
  const filtered = useMemo(() => filterAgents(list, query), [list, query]);
  const background = useStore((s) => s.background);
  const { projects, archived } = useMemo(
    () => groupByProject(filtered, "", (a) => triage.reasons.get(a.id) ?? null, (a) => backgroundActive(backgroundOf(a, background[a.id]))),
    [filtered, triage.reasons, background],
  );
  // A workflow still running behind a finished turn counts as working, as on the desktop.
  const working = useMemo(
    () => list.filter((a) => !a.archived && (a.status === "working" || a.status === "starting" || backgroundActive(backgroundOf(a, background[a.id])))).length,
    [list, background],
  );
  const active = list.filter((a) => !a.archived).length;
  // The computer's sections and order (none from an older Kvistcode or on a share link).
  const layout = useStore((s) => s.projectLayout);
  const arranged = useMemo(() => arrange(projects, layout), [projects, layout]);
  // While searching, only sections with a match show, and nothing is folded (as on the desktop).
  const sections = query ? arranged.sections.filter((g) => g.projects.length > 0) : arranged.sections;
  const renderProject = (p: ProjectGroup) => (
    <ProjectSection
      key={p.path || "none"}
      project={p}
      reasons={triage.reasons}
      open={!collapsed.has(p.path) || !!query}
      onToggle={() => toggleProject(p.path)}
      now={now}
    />
  );

  useLayoutEffect(() => {
    if (rail) return;
    window.scrollTo({ top: savedScroll, behavior: "instant" });
    return () => {
      savedScroll = window.scrollY;
    };
  }, [rail]);

  // The "N agents need you" banner at the top of the list: while it shows, it is the way to the inbox.
  const callout = !query && triage.count > 0 && list.length > 0;
  let body;
  if (stateStatus !== "ready" && list.length === 0) {
    body =
      stateStatus === "error" ? (
        <ErrorState title="Couldn't load your agents" body={stateError} onRetry={retryState} />
      ) : (
        <FleetSkeleton />
      );
  } else if (list.length === 0) {
    body = (
      <EmptyState
        icon="sparkle"
        tone="accent"
        title="No agents yet"
        body={hw("Start one from here with New agent, or in Kvistcode on your computer.")}
      />
    );
  } else {
    body = (
      <div className="space-y-6">
        {owner && <InstallTip />}
        {(list.length > 5 || owner) && (
          <div className="relative">
            <Icon name="search" size={17} className="pointer-events-none absolute top-1/2 left-3.5 -translate-y-1/2 text-steel" />
            <label htmlFor="fleet-search" className="sr-only">
              {owner ? "Search agents and conversations" : "Search agents"}
            </label>
            <input
              id="fleet-search"
              ref={searchRef}
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape" && query) {
                  e.preventDefault();
                  setQuery("");
                }
              }}
              placeholder={owner ? "Search agents and conversations" : "Search agents"}
              autoComplete="off"
              enterKeyHint="search"
              className="block h-11 w-full rounded-xl border border-line bg-panel pr-11 pl-10 text-[16px] text-fg outline-none placeholder:text-steel focus:border-accent/60 [&::-webkit-search-cancel-button]:appearance-none"
            />
            {query && (
              <button
                type="button"
                onClick={() => {
                  setQuery("");
                  searchRef.current?.focus({ preventScroll: true });
                }}
                aria-label="Clear search"
                className="press absolute top-0 right-0 inline-flex h-11 w-11 items-center justify-center rounded-xl text-steel active:text-fg"
              >
                <Icon name="x" size={17} />
              </button>
            )}
          </div>
        )}
        {query && !filtered.length && <p className="px-1 text-[14px] text-muted">No agents match "{query}".</p>}
        {callout && <NeedsYouCallout queue={triage.queue} />}
        {arranged.loose.map(renderProject)}
        {sections.map(({ section, projects: inside }) => (
          <SectionBlock
            key={section.id}
            section={section}
            projects={inside}
            open={!collapsed.has(sectionFoldKey(section.id)) || !!query}
            onToggle={() => toggleProject(sectionFoldKey(section.id))}
          >
            {inside.map(renderProject)}
          </SectionBlock>
        ))}
        {archived.length > 0 && (
          <section aria-labelledby="group-archived">
            <h2 id="group-archived" className="mb-2 flex items-center px-1">
              <button
                type="button"
                onClick={() => setShowArchived((v) => !v)}
                aria-expanded={showArchived}
                className="press -mx-1 flex h-11 items-center gap-1.5 rounded-lg px-1 text-[12px] font-semibold tracking-[0.08em] text-steel uppercase"
              >
                Archived
                <span className="tabular">{archived.length}</span>
                <Icon name="chevronDown" size={15} className={cn("transition-transform duration-150", !showArchived && "-rotate-90")} />
              </button>
            </h2>
            {showArchived && (
              <ul className="overflow-hidden rounded-2xl border border-line bg-panel edge">
                {archived.map((a, i) => (
                  <li key={a.id} className={cn(i > 0 && "border-t border-line/70")}>
                    <AgentRowMenu agent={a} buttonClassName={ROW_MENU}>
                      <AgentRow agent={a} now={now} reason={null} />
                    </AgentRowMenu>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}
        {owner && query && <ConversationSearch query={query} />}
      </div>
    );
  }

  return (
    <div className={rail ? "flex h-dvh flex-col" : "flex min-h-dvh flex-col"}>
      <TopBar
        left={
          <div className="flex min-w-0 items-center gap-2.5 pl-2.5">
            <AppMark size={24} />
            <div className="min-w-0">
              <h1 className="text-[17px] leading-tight font-semibold tracking-[-0.01em] text-fg">Kvistcode</h1>
              {stateStatus === "ready" && (
                <p className="truncate text-[12px] leading-tight text-muted">
                  {plural(active, "agent")}
                  {working > 0 && ` · ${working} working`}
                </p>
              )}
            </div>
          </div>
        }
        right={
          <div className="flex items-center gap-0.5">
            <ConnectionPill compact quiet className="mr-1.5" />
            {owner && <IconButton icon="gauge" label="Usage" onClick={() => navigate({ name: "usage" })} />}
            {!callout && <IconButton icon="inbox" label="Needs you" badge={triage.count} tone="warn" onClick={() => navigate({ name: "inbox" })} />}
            <IconButton icon="sliders" label="Settings" onClick={() => setSettings(true)} />
          </div>
        }
      />
      {rail ? (
        <main className="scroll-thin min-h-0 flex-1 overflow-y-auto overscroll-contain px-3 pt-3 pb-4">{body}</main>
      ) : (
        <main className="mx-auto w-full max-w-[860px] flex-1 px-safe pt-4 pb-[calc(96px+var(--safe-bottom))]">{body}</main>
      )}
      {rail && owner && stateStatus === "ready" && (
        <div className="border-t border-line/70 p-3">
          <Button variant="primary" icon="plus" className="w-full" disabled={offline} onClick={() => navigate({ name: "new" })}>
            {offline ? "Offline. Reconnect to start an agent." : "New agent"}
          </Button>
        </div>
      )}
      {!rail && owner && stateStatus === "ready" && (
        <div className="pointer-events-none fixed right-[max(16px,var(--safe-right))] bottom-[max(18px,calc(var(--safe-bottom)+10px))] z-30 flex flex-col items-end gap-2">
          {offline && (
            <p role="status" className="animate-fade rounded-full border border-line-strong bg-card px-3 py-1 text-[12.5px] text-muted edge">
              Offline. Reconnect to start an agent.
            </p>
          )}
          <button
            type="button"
            disabled={offline}
            onClick={() => navigate({ name: "new" })}
            className={cn(
              "press pointer-events-auto inline-flex h-14 items-center gap-2 rounded-full pr-5 pl-4 text-[15.5px] font-semibold",
              offline
                ? "border border-line-strong bg-raised text-steel"
                : "animate-enter bg-fg text-base shadow-[0_10px_28px_-10px_var(--pop-shadow)]",
            )}
          >
            <Icon name="plus" size={22} strokeWidth={2.4} />
            New agent
          </button>
        </div>
      )}
      <SettingsSheet open={settings} onClose={() => setSettings(false)} />
    </div>
  );
}

/** Folded projects by folder path, and sections by `section:<id>` (legacy key: installed phones keep their folds). */
const COLLAPSED_KEY = "armada.fleet.collapsed";

function loadCollapsed(): Set<string> {
  try {
    const raw: unknown = JSON.parse(storage.get(COLLAPSED_KEY) ?? "[]");
    return new Set(Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

/** "2 blocked · 1 to review": what the queue holds, in the words of its sections. */
function queueSummary(queue: readonly TriageEntry[]): string {
  const review = queue.filter((e) => e.reason === "done").length;
  const blocked = queue.length - review;
  return [blocked ? `${blocked} blocked` : null, review ? `${review} to review` : null].filter(Boolean).join(" · ");
}

function NeedsYouCallout({ queue }: { queue: readonly TriageEntry[] }) {
  const blocked = queue.some((e) => e.reason !== "done");
  return (
    <button
      type="button"
      onClick={() => navigate({ name: "inbox" })}
      className={cn(
        "press animate-enter flex w-full items-center gap-3 rounded-2xl border p-3 pr-2 text-left",
        "border-line bg-card",
      )}
    >
      <span className={cn("inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-xl", blocked ? "bg-warn/12 text-warn" : "bg-ok/12 text-ok")}>
        <Icon name={blocked ? "shield" : "check"} size={20} strokeWidth={2} />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[15px] font-semibold text-fg">{needsYouLabel(queue.length)}</span>
        <span className="block truncate text-[13px] text-muted">{queueSummary(queue)}</span>
      </span>
      <span className={cn("inline-flex h-11 shrink-0 items-center gap-0.5 pr-1 pl-2 text-[14px] font-semibold", blocked ? "text-warn" : "text-ok")}>
        <span className="max-[359px]:sr-only">Open</span>
        <Icon name="chevronRight" size={18} />
      </span>
    </button>
  );
}

/** One of the computer's sections: a heading over its projects that folds them. */
function SectionBlock({
  section,
  projects,
  open,
  onToggle,
  children,
}: {
  section: LayoutSection;
  projects: readonly ProjectGroup[];
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const id = `section-${section.id}`;
  const needs = projects.reduce((n, p) => n + p.needs, 0);
  return (
    <section aria-labelledby={id}>
      <h2 id={id} className="border-b border-line/70 pb-1">
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={open}
          className="press-row -mx-1 flex min-h-12 w-[calc(100%+8px)] items-center gap-2 rounded-xl px-1 text-left"
        >
          <Icon name="chevronDown" size={16} className={cn("shrink-0 text-steel transition-transform duration-150", !open && "-rotate-90")} />
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[12.5px] leading-[16px] font-semibold tracking-[0.08em] text-muted uppercase">{section.name}</span>
            <span className="block truncate text-[12.5px] leading-[16px] text-steel">{sectionSummary(projects)}</span>
          </span>
          {!open && needs > 0 && (
            <span className="inline-flex h-6 shrink-0 items-center gap-1.5 text-[12.5px] font-semibold text-warn tabular">
              <span className="h-1.5 w-1.5 rounded-full bg-warn" aria-hidden />
              {needs} {needs === 1 ? "needs" : "need"} you
            </span>
          )}
        </button>
      </h2>
      {open && projects.length > 0 && <div className="space-y-5 pt-3">{children}</div>}
    </section>
  );
}

/** One project: a header (name, counts; "N need you" while folded, the rows say it when open) that folds its agents. */
const ProjectSection = memo(function ProjectSection({
  project,
  reasons,
  open,
  onToggle,
  now,
}: {
  project: ProjectGroup;
  reasons: ReadonlyMap<string, NeedsReason>;
  open: boolean;
  onToggle: () => void;
  now: number;
}) {
  const id = `project-${project.path || "none"}`;
  return (
    <section aria-labelledby={id}>
      <h2 id={id} className="mb-1.5 flex items-center">
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={open}
          className="press-row -mx-1 flex min-h-12 min-w-0 flex-1 items-center gap-2 rounded-xl px-1 text-left"
        >
          <Icon name="chevronDown" size={16} className={cn("shrink-0 text-steel transition-transform duration-150", !open && "-rotate-90")} />
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[15.5px] leading-tight font-semibold text-fg">{project.name}</span>
            <span className="block truncate text-[12.5px] leading-tight text-steel">{projectSummary(project)}</span>
          </span>
          {!open && project.needs > 0 && (
            <span className="inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full bg-warn/14 px-2.5 text-[12px] font-semibold text-warn tabular">
              <span className="h-1.5 w-1.5 rounded-full bg-warn" aria-hidden />
              {project.needs} {project.needs === 1 ? "needs" : "need"} you
            </span>
          )}
        </button>
        <ProjectMenu name={project.name} agents={project.agents} className="-mr-2 h-11 w-11" />
      </h2>
      {open && (
        <ul className="lifted overflow-hidden rounded-2xl border border-line">
          {project.agents.map((a, i) => (
            <li key={a.id} className={cn(i > 0 && "border-t border-line/70")}>
              <AgentRowMenu agent={a} buttonClassName={ROW_MENU}>
                <AgentRow agent={a} now={now} reason={reasons.get(a.id) ?? null} />
              </AgentRowMenu>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
});

/** The row's ⋯ (hover or keyboard focus; on touch, long-press the row), over the time. */
const ROW_MENU = "top-2 right-2 h-8 w-8 bg-raised";

const AgentRow = memo(function AgentRow({ agent, now, reason }: { agent: Agent; now: number; reason: string | null }) {
  const account = useStore((s) => accountOf(s.accounts, agent));
  const customAgents = useStore((s) => s.customAgents);
  const pending = useAgentPending(agent);
  // Only the kind of what's waiting (a string, so streamed updates don't re-render the row).
  const pendingKind = useStore((s) => pendingKindOf(permissionIndex(s.permissions).get(agent.id)));
  const id = agentIdentity(agent, customAgents);
  const preview = agent.lastMessage ? plainPreview(agent.lastMessage) : null;
  const limited = isUsageLimited(agent);
  const shown = statusWith(agent, useBackground(agent));
  // One definition of "needs you" (lib/triage), the same as the badge and the queue.
  const needs = reason !== null && reason !== "done";
  const pendingIcon = pendingKind === "question" ? "sparkle" : "shield";
  // Open on the right, in the wide layout.
  const route = useRoute();
  const selected = (route.name === "agent" || route.name === "review") && route.agentId === agent.id;

  return (
    <button
      type="button"
      onClick={() => navigate({ name: "agent", agentId: agent.id })}
      aria-current={selected ? "page" : undefined}
      className={cn("press-row relative flex w-full items-start gap-3 px-3.5 py-3 text-left", selected && "bg-raised")}
    >
      {needs && <span className="absolute inset-y-3 left-0 w-[3px] rounded-r-full bg-warn" aria-hidden />}
      <ProviderBadge agent={agent} size={42} status={limited ? "needs_permission" : shown.status} className="mt-0.5" />
      <span className="min-w-0 flex-1">
        <span className="flex items-baseline gap-2">
          <span className={cn("min-w-0 flex-1 truncate text-[15.5px] leading-snug", agent.unread ? "font-semibold text-fg" : "font-medium text-fg/95")}>
            {agent.title}
          </span>
          <span className="flex shrink-0 items-center gap-1.5 text-[12.5px] text-steel tabular" title={relativeTimeLong(agent.lastActivityAt, now)}>
            {agent.unread && <span className="h-2 w-2 rounded-full bg-accent" aria-label="Unread" />}
            {relativeTime(agent.lastActivityAt, now)}
          </span>
        </span>
        <span className="mt-0.5 flex min-w-0 items-center gap-1.5 text-[13px] leading-snug">
          {limited ? (
            <span className="min-w-0 shrink truncate font-medium text-warn">{resumesLabel(agent, now) ?? USAGE_LIMIT_LABEL}</span>
          ) : agent.budgetHold ? (
            <span className="shrink-0 font-medium text-warn">{holdLabel(agent.budgetHold)}</span>
          ) : (
            <StatusText status={shown.status} label={shown.label ?? undefined} className="shrink-0" />
          )}
          <span className="text-line-strong" aria-hidden>
            ·
          </span>
          {account ? (
            <span className="flex max-w-[50%] min-w-0 shrink-0 items-center gap-1.5 text-muted">
              <AccountDot color={safeColor(account.color)} size={7} />
              <span className="truncate">{account.name}</span>
            </span>
          ) : (
            <span className="max-w-[50%] shrink-0 truncate text-muted">{id.short}</span>
          )}
          <ReviewBadge state={agent.autoReviewState} className="ml-auto" />
        </span>
        {(preview || pending > 0) && (
          <span className="mt-1 flex items-start gap-2">
            <span className="line-clamp-2 min-w-0 flex-1 text-[13.5px] leading-[1.4] text-muted">
              {preview ?? (pending > 0 ? "Waiting for you" : "")}
            </span>
            {pending > 0 && (
              <span className="mt-px inline-flex h-[22px] shrink-0 items-center gap-1 rounded-md border border-warn/40 bg-warn/12 px-1.5 text-[12px] font-semibold text-warn tabular">
                <Icon name={pendingIcon} size={12} strokeWidth={2.4} />
                {pending}
                <span className="sr-only"> waiting for {pendingKind === "question" ? "an answer" : "approval"}</span>
              </span>
            )}
          </span>
        )}
      </span>
    </button>
  );
});

function FleetSkeleton() {
  return (
    <div className="space-y-6" aria-busy="true" aria-label="Loading agents">
      {[3, 4].map((n, g) => (
        <div key={g}>
          <div className="skeleton mb-3 ml-1 h-3 w-24" />
          <div className="overflow-hidden rounded-2xl border border-line bg-panel">
            {Array.from({ length: n }, (_, i) => (
              <div key={i} className={cn("flex gap-3 px-3.5 py-3.5", i > 0 && "border-t border-line/70")}>
                <div className="skeleton h-[42px] w-[42px] shrink-0 rounded-xl" />
                <div className="flex-1 space-y-2 pt-0.5">
                  <div className="flex justify-between gap-6">
                    <div className="skeleton h-4 w-[55%]" />
                    <div className="skeleton h-3 w-8" />
                  </div>
                  <div className="skeleton h-3 w-[40%]" />
                  <div className="skeleton h-3 w-[85%]" />
                </div>
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

function StopAll({ onDone }: { onDone: () => void }) {
  const agents = useStore((s) => s.agents);
  const running = useMemo(() => stoppable(Object.values(agents)), [agents]);
  if (!running.length) return null;
  return (
    <Button
      variant="secondary"
      size="lg"
      icon="power"
      className="mt-4 w-full"
      onClick={async () => {
        const ok = await confirmAction({
          title: running.length === 1 ? "Stop the running agent?" : `Stop all ${running.length} agents?`,
          body: stopAllBody(running),
          confirmLabel: "Stop all",
          destructive: true,
        });
        if (!ok) return;
        onDone();
        await Promise.all(running.map((a) => stopAgent(a.id)));
      }}
    >
      Stop all agents ({running.length})
    </Button>
  );
}

export function SettingsSheet({ open, onClose }: { open: boolean; onClose: () => void }) {
  const session = useStore((s) => s.session);
  const unpairing = useStore((s) => !!s.busy.unpair);
  const canRevoke = useCan("remote_revoke_device");
  const [confirm, setConfirm] = useState(false);
  const owner = session?.scope === "owner";
  return (
    <Sheet
      open={open}
      onClose={() => {
        setConfirm(false);
        onClose();
      }}
      title="This device"
      description={session?.machine ? `Paired with ${session.machine}` : hw("Paired with Kvistcode on your computer")}
    >
      <dl className="divide-y divide-line/70">
        <Row label="Connected to">
          <span className="font-mono text-[13px]">{location.host}</span>
        </Row>
        <Row label="Status">
          <ConnectionPill />
        </Row>
        <Row label="Access">{!owner ? "Read-only" : session?.level === "full" ? "Full access" : "Phone access"}</Row>
        {session?.version && !(isHeadless() && owner) && <Row label="Kvistcode version">{session.version}</Row>}
        {isHeadless() && owner && (
          <Row label="Layout">
            <Button size="sm" variant="secondary" onClick={openDesktopView}>
              Desktop view
            </Button>
          </Row>
        )}
      </dl>
      {session?.tlsFingerprint && (
        <div className="border-t border-line/70">
          <CertificateRow fingerprint={session.tlsFingerprint} />
        </div>
      )}
      {isHeadless() && owner && (
        <div className="border-t border-line/70">
          <ServerUpdateRow />
        </div>
      )}
      {owner && <DevicesSection />}
      {owner && <ResponseStyleRow />}
      <AppearanceRow />
      {installTipApplies() && (
        <div className="mt-4">
          <InstallTip dismissible={false} />
        </div>
      )}
      {owner && <StopAll onDone={onClose} />}
      <p className="mt-4 text-body text-muted">
        Anyone with this device can approve requests and send prompts.{" "}
        {!isHeadless() ? "You can sign devices out in Settings → Phone & remote on your computer." : !canRevoke ? "A browser with full access can sign devices out." : null}
      </p>
      {confirm ? (
        <div className="mt-4 rounded-2xl border border-err/30 bg-err/[0.06] p-3">
          <p className="text-[14px] text-fg">Unpair this device? You'll need to scan the QR code again to reconnect.</p>
          <div className="mt-3 grid grid-cols-2 gap-2">
            <Button variant="secondary" onClick={() => setConfirm(false)}>
              Cancel
            </Button>
            <Button variant="danger" icon="unlink" loading={unpairing} onClick={() => void unpair()}>
              Unpair
            </Button>
          </div>
        </div>
      ) : (
        <Button variant="danger" size="lg" icon="unlink" className="mt-4 w-full" onClick={() => setConfirm(true)}>
          Unpair this device
        </Button>
      )}
    </Sheet>
  );
}

/** The headless server also serves the desktop app's own layout (at /desktop/); remembered for `/`. */
function openDesktopView() {
  storage.set(WEB_UI_KEY, "desktop");
  location.assign("/desktop/");
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex min-h-12 items-center justify-between gap-4 py-2">
      <dt className="text-[14px] text-muted">{label}</dt>
      <dd className="min-w-0 truncate text-right text-[14px] text-fg">{children}</dd>
    </div>
  );
}
