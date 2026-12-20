import {
  FolderCog,
  Archive,
  ArchiveRestore,
  ArrowRightLeft,
  CalendarPlus,
  Columns2,
  Code2,
  Shrink,
  Power,
  Radio,
  Download,
  Gauge,
  Repeat,
  Ellipsis,
  FolderOpen,
  GitCompare,
  GitFork,
  Globe,
  Maximize2,
  PanelBottom,
  PanelLeftOpen,
  PanelRight,
  PanelRightClose,
  PanelRightOpen,
  Plus,
  Pencil,
  Play,
  ShieldAlert,
  ShieldCheck,
  SquareTerminal,
  Trash2,
  X,
} from "lucide-react";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import { archiveAgent, attempt, exportConversation, renameAgent, resumeAgent, stopAgent } from "@/lib/actions";
import { liveTail } from "@/lib/agents";
import { terminalResumeCommand } from "@/lib/externalSessions";
import { ptyPayload } from "@/lib/shellRun";
import { runInNewTerminal } from "@/store/workspace";
import { resumesShort } from "@/lib/limitResume";
import { agentDerived } from "./derived";
import { editStats } from "./editStats";
import { headerFold, headerSaysStatus, TILE_STATUS_WORD_WIDTH, tileStatusWord } from "./headerFold";
import { canCompact, compactContext, contextRatio } from "./compact";
import { api } from "@/lib/api";
import { capability } from "@/lib/capabilities";
import { CUSTOM_ACCOUNT_ID, PROVIDERS } from "@/lib/providers";
import type { Agent, CustomAgent, Provider } from "@/lib/types";
import { basename, cn, modKey } from "@/lib/utils";
import { useAgentListLayout } from "@/hooks/useAgentListLayout";
import { useElementWidth } from "@/hooks/useElementWidth";
import { MAX_TILES, tileIdsFor } from "@/lib/helpers";
import { headerTier } from "@/lib/layout";
import { selectFromAgents } from "@/lib/memoSelector";
import { useApp } from "@/store/app";
import { hasNewServer, previewOf, togglePreview, usePreview } from "@/store/preview";
import { openToolkit } from "@/store/toolkit";
import { openPathInEditor, useEditors } from "@/store/editors";
import { useUi } from "@/store/ui";
import { removeFromView, showAlone } from "@/store/tiles";
import { ProviderGlyph } from "../ProviderGlyph";
import { StatusDot } from "../StatusDot";
import { AddAgents } from "./AddAgents";
import { BudgetChip } from "./BudgetChip";
import { STATUS } from "@/lib/providers";
import { useStatusView, type StatusView } from "@/store/background";
import { ConfirmDialog } from "../ui/alert-dialog";
import { Button } from "../ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "../ui/menu";
import { Tooltip } from "../ui/tooltip";
import { IssuesButton, IssuesMenuItems } from "../git/IssuesButton";
import { PERMISSION_DESCRIPTION } from "../home/PermissionModeChip";
import { isFullAccess } from "./composerModes";
import { PrChip } from "./PrChip";
import { ResumesAt } from "./ResumesAt";
import { HelperOfLine, SyncChip } from "./HelperBits";
import { AutoReviewBadge } from "../review/AutoReviewPanel";
import { reviewNeedsSaying } from "@/lib/autoReview";

const EMPTY_CUSTOM: CustomAgent[] = [];

/** Whether the Preview pane is open, a dev server is live, and one of them is new. Primitives: no render per frame. */
function usePreviewStatus(agentId: string) {
  const open = usePreview((s) => previewOf(s, agentId).open);
  const hasLive = usePreview((s) => previewOf(s, agentId).live.length > 0);
  const fresh = usePreview((s) => hasNewServer(previewOf(s, agentId)));
  const available = open || hasLive;
  const label = open ? "Close preview" : fresh ? "Open preview (new server detected)" : "Open preview";
  return { open, available, fresh: fresh && !open, label };
}

/** Opens / closes the right-side Preview pane; shown while a dev server is live (or the pane is open). */
function PreviewChip({ agentId, showLabel }: { agentId: string; showLabel: boolean }) {
  const { open, available, fresh, label } = usePreviewStatus(agentId);
  if (!available) return null;
  return (
    <Tooltip content={label} shortcut={[modKey, "⇧", "P"]}>
      <Button
        size={showLabel ? "sm" : "icon"}
        variant={open ? "secondary" : "ghost"}
        aria-label={label}
        aria-pressed={open}
        onClick={() => togglePreview(agentId)}
        className="relative"
      >
        <Globe className={showLabel ? "!h-3.5 !w-3.5" : undefined} />
        {showLabel && "Preview"}
        {fresh && (
          <span
            className="absolute -right-0.5 -top-0.5 h-2 w-2 rounded-full bg-accent ring-2 ring-base"
            role="img"
            aria-label="New server detected"
          />
        )}
      </Button>
    </Tooltip>
  );
}

/** How a header behaves as one tile of a tiled helper group. */
export interface HeaderTile {
  /** The focused tile owns the inspector and preview. */
  focused: boolean;
  /** First tile: carries the agent-list toggle. */
  first: boolean;
  /** 1-based position among the agents shown together. */
  index?: number;
}

function AgentHeaderImpl({ agent, tile }: { agent: Agent; tile?: HeaderTile }) {
  const { editors, preferred: preferredEditor } = useEditors();
  const view = useStatusView(agent);
  const { done } = view;
  // One quiet line. Review and the panel toggles stay beside ⋯; every other action lives in it.
  const list = useAgentListLayout();
  // Measured outside the padding the tier picks (see Composer): `width` is the content width at px-5.
  const [ref, outerWidth] = useElementWidth<HTMLElement>("border");
  const width = outerWidth > 0 ? Math.max(1, outerWidth - 40) : 0;
  // full: labelled buttons · icons: icon buttons · compact: secondary actions live in ⋯
  const tier = headerTier(width, !!tile);
  // Live helpers (for a main agent): drives the "N helpers" chip and the tile toggle.
  const agentId = agent.id;
  const isHelper = !!agent.parentId;
  const helperCount = useApp(
    useMemo(
      () =>
        selectFromAgents((agents) =>
          isHelper ? 0 : Object.values(agents).filter((a) => a.parentId === agentId && !a.archived).length,
        ),
      [agentId, isHelper],
    ),
  );
  const inspectorOpen = useUi((s) => s.inspectorOverlay);
  const workspaceOpen = useUi((s) => s.workspaceOpen);
  // Only when Kvistcode knows the provider's own session id.
  const resumeCommand = terminalResumeCommand(agent);
  const workspaceRoom = useUi((s) => s.workspaceRoom);
  // Details: a card over the conversation.
  const toggleInspector = () => useUi.getState().setInspectorOverlay(!inspectorOpen);
  const setReviewAgent = useUi((s) => s.setReviewAgent);
  const setHandoffAgent = useUi((s) => s.setHandoffAgent);
  const setDeleteAgent = useUi((s) => s.setDeleteAgent);
  const busy = agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission";
  const resumable = agent.status === "interrupted" || agent.status === "stopped";
  const live = agent.status === "working" || agent.status === "starting";
  // Primitive selectors: only re-render when the derived value changes, not on every delta.
  const tail = useApp((s) => (live ? liveTail(s.items[agent.id]) : null));
  const changed = useApp((s) => (agent.worktree ? agentDerived(agent.id, s.items[agent.id]).changedCount : 0));
  const [confirmShutdown, setConfirmShutdown] = useState(false);
  const [renaming, setRenaming] = useState(false);
  // "Add agents" lives in the ⋯ menu; its popover keeps its own (hidden) anchor button next to ⋯.
  const addRef = useRef<HTMLSpanElement>(null);
  const keepFocus = useRef(true);
  const tileGroup = useUi((s) => s.tileGroup);
  const tileHelpers = useUi((s) => s.tileHelpers);
  const shownCount = useApp((s) => tileIdsFor(s.agents, agent.id, tileGroup, tileHelpers).length);
  const addRoom = MAX_TILES - Math.max(1, shownCount);
  // In a grid of agents started together or put together by hand (not a main agent and its helpers).
  const inGroup = shownCount > 1 && !!tileGroup?.includes(agent.id);
  const otherEditors = editors.filter((ed) => ed.id !== preferredEditor?.id);
  // Narrow headers (a tile in a 2-up grid is about 400px) drop the budget chip, then fold every secondary
  // button into ⋯, so the title always keeps room.
  const { noBudget, tight } = headerFold(width);
  /** Room for "project /" before the title. */
  const crumb = width === 0 || width >= 720;
  const ownsPanels = !tile || tile.focused;
  // A tile with room names a state that wants you beside its dot.
  const statusWord = tile && (width === 0 || width >= TILE_STATUS_WORD_WIDTH) ? tileStatusWord(view) : null;
  const preview = usePreviewStatus(agent.id);
  const iconSize = tier === "compact" ? "icon-sm" : "icon";
  // Whether the ⋯ menu leads with the folded buttons (Resume, Review, Preview, details, tiled helpers).
  const folded =
    (tight && (!!agent.worktree || ownsPanels)) ||
    (resumable && !busy) ||
    helperCount > 0 ||
    isHelper ||
    shownCount > 1;
  const newServer = tight && ownsPanels && preview.fresh;
  const moreLabel = newServer ? "More actions (new server detected)" : "More actions";

  const scheduleThis = () => {
    const first = useApp.getState().items[agent.id]?.find((i) => i.kind === "user_message");
    useUi.getState().openScheduleFor({
      name: agent.title,
      provider: agent.provider,
      accountId: agent.accountId,
      customAgentId: agent.customAgentId,
      projectPath: agent.projectPath,
      prompt: first && first.kind === "user_message" ? first.text : "",
      worktree: agent.worktree,
    });
  };

  return (
    <header
      ref={ref}
      className={cn(
        "relative shrink-0 border-b border-line/50 bg-transparent",
        tier === "compact" ? "px-3" : "px-5",
      )}
    >
      {/* Fixed height: title + one meta line on the left, status/chips/actions on the right.
          Nothing wraps, so switching agents or states never moves the conversation. */}
      <div
        className={cn(
          "flex min-w-0 items-center",
          tile ? "h-11" : "h-[52px]",
          tight ? "gap-2" : "gap-2.5",
        )}
      >
        {(!list.docked || !list.open) && (!tile || tile.first) && (
          <Tooltip content="Show agents" shortcut={[modKey, "B"]}>
            <Button size="icon" variant="ghost" aria-label="Show agent list" onClick={list.toggle} className="-ml-1">
              <PanelLeftOpen />
            </Button>
          </Tooltip>
        )}
        {tile?.index && (
          // The number ⌘1–9 goes to while the grid is shown.
          <Tooltip content="Go to this tile" shortcut={[modKey, String(tile.index)]}>
            <span
              className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-md border border-line-strong bg-card px-1 text-micro font-semibold text-muted tabular"
              aria-label={`Tile ${tile.index}`}
            >
              {tile.index}
            </span>
          </Tooltip>
        )}
        <ProviderGlyph provider={agent.provider} customAgentId={agent.customAgentId} size="sm" />
        {/* One line: "project / title". The title takes the room only while it is being renamed. */}
        <div className={cn("flex min-w-[104px] items-center gap-2", renaming && "flex-1")}>
          {/* The project is the first thing to go when the line gets short: the title matters more. */}
          {crumb && <Crumb agent={agent} />}
          <EditableTitle agent={agent} editing={renaming} setEditing={setRenaming} />
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {!tile && !tight ? (
            <QuietStatus view={view} tail={tail} />
          ) : statusWord ? (
            // A tile with room: a state that wants you is said in a word, not by colour alone.
            <Tooltip content={view.limited ? <LimitText agent={agent} /> : (view.detail ?? tail ?? view.meta.label)}>
              <span
                className="inline-flex h-6 min-w-0 shrink-0 items-center gap-1.5 text-small font-medium"
                style={{ color: view.meta.colorVar }}
              >
                <StatusDot status={view.dot} size={6} done={done} limited={view.limited} />
                {statusWord}
              </span>
            </Tooltip>
          ) : (
            // A tile or a tight header: the status as a dot, its words in the tooltip.
            <Tooltip content={view.detail ? `${view.pill}. ${view.detail}` : view.meta.label}>
              <span
                className="flex h-6 w-5 items-center justify-center"
                role="img"
                aria-label={view.background || view.limited ? view.pill : STATUS[agent.status].label}
              >
                <StatusDot status={view.dot} size={8} done={done} limited={view.limited} />
              </span>
            </Tooltip>
          )}
          {agent.sandboxActive &&
            (tight ? (
              <Tooltip
                content={`Sandboxed (${agent.sandboxActive.backend} · ${agent.sandboxActive.network ? "network allowed" : "no network"})`}
              >
                <span
                  role="img"
                  aria-label={`Sandboxed (${agent.sandboxActive.backend} · ${agent.sandboxActive.network ? "network allowed" : "no network"})`}
                  className="flex h-6 w-5 items-center justify-center text-ok"
                >
                  <ShieldCheck className="h-3.5 w-3.5" />
                </span>
              </Tooltip>
            ) : (
              <Tooltip
                content={`Sandboxed (${agent.sandboxActive.backend} · ${agent.sandboxActive.network ? "network allowed" : "no network"})`}
              >
                <Chip className="border-ok/35 bg-ok/10 text-ok">
                  <ShieldCheck className="h-3 w-3 shrink-0" />
                </Chip>
              </Tooltip>
            ))}
          {/* Always shown, at every size: this agent has no limits. */}
          {isFullAccess(agent) && (
            <Tooltip content={`Full access. ${PERMISSION_DESCRIPTION.full} Change it from the Permissions menu.`}>
              {tight ? (
                <span role="img" aria-label="Full access" className="flex h-6 w-5 items-center justify-center text-err">
                  <ShieldAlert className="h-3.5 w-3.5" />
                </span>
              ) : (
                <Chip className="border-err/40 bg-err/10 text-err">
                  <ShieldAlert className="h-3 w-3 shrink-0" />
                  <span className={cn(tier !== "full" && "sr-only")}>Full access</span>
                </Chip>
              )}
            </Tooltip>
          )}
          {agent.rateLimited &&
            !(statusWord && view.limited) &&
            (tight ? (
              <LimitMark agent={agent} />
            ) : (
              <Chip className="border-warn/35 bg-warn/10 text-warn">
                <Gauge className="h-3 w-3" />
                <ResumesAt agent={agent} fallback={tier === "full" ? "Rate limited" : "Limit"} />
              </Chip>
            ))}
          {isHelper && !tight && <SyncChip agent={agent} />}
          {/* The account and the full budget meter are in the details card; the header warns near a limit. */}
          {!noBudget && <BudgetChip agent={agent} compact={tier !== "full"} always nearOnly />}
          {!tile && !tight && <PrChip agent={agent} compact />}
          {/* A review is said here while it runs or when it found something critical; the rest is in details. */}
          {agent.autoReviewState && !tight && reviewNeedsSaying(agent.autoReviewState) && (
            <button
              type="button"
              onClick={() => setReviewAgent(agent.id)}
              className="rounded-full transition-opacity hover:opacity-85 focus-visible:outline-2 focus-visible:outline-accent"
              title="Open the second opinion's findings"
            >
              <AutoReviewBadge state={agent.autoReviewState} compact />
            </button>
          )}
        </div>
        <div className="relative ml-auto flex shrink-0 items-center gap-1">
          {agent.worktree && !tight && (
            <ReviewButton agentId={agent.id} count={changed} onClick={() => setReviewAgent(agent.id)} />
          )}
          {ownsPanels && !tight && <PreviewChip agentId={agent.id} showLabel={false} />}
          {!tile && !tight && !isHelper && (
            <IssuesButton agentId={agent.id} projectPath={agent.projectPath} size={iconSize} />
          )}
          {!tile && !tight && (
            <Tooltip
              content={`${workspaceOpen ? "Hide" : "Show"} the terminal panel${workspaceRoom === 0 ? " (window is small)" : ""}`}
              shortcut={[modKey, "`"]}
            >
              <Button
                size={iconSize}
                variant="ghost"
                aria-label="Terminal panel"
                aria-pressed={workspaceOpen}
                onClick={() => useUi.getState().setWorkspaceOpen(!workspaceOpen)}
                className={cn(workspaceOpen && "bg-raised text-fg")}
              >
                <PanelBottom />
              </Button>
            </Tooltip>
          )}
          {ownsPanels && !tight && (
            <Tooltip content={inspectorOpen ? "Hide the details" : "Show the details"}>
              <Button
                size={iconSize}
                variant="ghost"
                aria-label="Details"
                aria-pressed={inspectorOpen}
                onClick={toggleInspector}
                className={cn(inspectorOpen && "bg-raised text-fg")}
              >
                <PanelRight />
              </Button>
            </Tooltip>
          )}
          <DropdownMenu>
            <Tooltip content={moreLabel}>
              <DropdownMenuTrigger asChild>
                <Button size={iconSize} variant="ghost" aria-label={moreLabel} className="relative">
                  <Ellipsis />
                  {newServer && (
                    <span
                      className="absolute -right-0.5 -top-0.5 h-2 w-2 rounded-full bg-accent ring-2 ring-base"
                      aria-hidden
                    />
                  )}
                </Button>
              </DropdownMenuTrigger>
            </Tooltip>
            <DropdownMenuContent
              align="end"
              onCloseAutoFocus={(e) => {
                // The Add agents popover is opening: keep focus off the ⋯ button so it stays open.
                if (!keepFocus.current) e.preventDefault();
                keepFocus.current = true;
              }}
            >
              {/* What the buttons would have shown lives here, so the title keeps the room. */}
              {resumable && !busy && (
                <DropdownMenuItem onSelect={() => void resumeAgent(agent)}>
                  <Play /> Resume
                </DropdownMenuItem>
              )}
              {tight && agent.worktree && (
                <DropdownMenuItem onSelect={() => setReviewAgent(agent.id)}>
                  <GitCompare /> Review changes{changed > 0 ? ` (${changed} file${changed === 1 ? "" : "s"})` : "…"}
                </DropdownMenuItem>
              )}
              {tight && ownsPanels && preview.available && (
                <DropdownMenuItem shortcut={`${modKey}+Shift+P`} onSelect={() => togglePreview(agent.id)}>
                  <Globe /> {preview.label}
                </DropdownMenuItem>
              )}
              {tight && ownsPanels && (
                <DropdownMenuItem onSelect={toggleInspector}>
                  {inspectorOpen ? <PanelRightClose /> : <PanelRightOpen />}
                  {inspectorOpen ? "Hide details" : "Show details"}
                </DropdownMenuItem>
              )}
              {!crumb && agent.parentId && (
                <DropdownMenuItem onSelect={() => useUi.getState().openAgent(agent.parentId!)}>
                  <GitFork /> Open the main agent
                </DropdownMenuItem>
              )}
              {/* In a grid put together by hand or started together; a main agent's helpers have their own toggle. */}
              {inGroup && (
                <DropdownMenuItem onSelect={() => showAlone(agent.id)}>
                  <Maximize2 /> Show alone
                </DropdownMenuItem>
              )}
              {shownCount > 1 && (
                <DropdownMenuItem onSelect={() => removeFromView(agent.id)}>
                  <X /> Remove from this view
                </DropdownMenuItem>
              )}
              {(helperCount > 0 || isHelper) && !inGroup && (
                <DropdownMenuItem
                  onSelect={() => {
                    // Shown alone with tiling on: tile them again.
                    if (shownCount <= 1) useUi.setState({ tileGroup: null });
                    useUi.getState().setTileHelpers(shownCount <= 1);
                  }}
                >
                  <Columns2 />
                  {shownCount > 1
                    ? "Show one pane"
                    : isHelper
                      ? "Tile helpers"
                      : `Tile ${helperCount} helper${helperCount === 1 ? "" : "s"}`}
                </DropdownMenuItem>
              )}
              {folded && <DropdownMenuSeparator />}
              <DropdownMenuLabel>Agent</DropdownMenuLabel>
              {ownsPanels && (
                <DropdownMenuItem
                  disabled={addRoom <= 0}
                  onSelect={() => {
                    keepFocus.current = false;
                    setTimeout(() => addRef.current?.querySelector("button")?.click(), 0);
                  }}
                >
                  <Plus /> {addRoom <= 0 ? `Add agents (${MAX_TILES} is the most shown)` : "Add agents…"}
                </DropdownMenuItem>
              )}
              <HandoffSub agent={agent} onCustom={() => setHandoffAgent(agent)} />
              {!isHelper && (
                <DropdownMenuItem
                  disabled={agent.autoReviewState?.status === "running"}
                  onSelect={() => void attempt("Couldn't start the second opinion", () => api.runAutoReview(agent.id))}
                >
                  <ShieldCheck />
                  {agent.autoReviewState?.status === "running" ? "Second opinion running…" : "Get a second opinion"}
                </DropdownMenuItem>
              )}
              {!isHelper && <IssuesMenuItems agentId={agent.id} projectPath={agent.projectPath} />}
              <DropdownMenuItem
                onSelect={() => {
                  keepFocus.current = false;
                  // After the menu has closed, so it doesn't pull focus back from the field.
                  setTimeout(() => setRenaming(true), 50);
                }}
              >
                <Pencil /> Rename
              </DropdownMenuItem>
              {agent.provider !== "custom" && (
                <DropdownMenuItem onSelect={() => useUi.getState().setMoveAgent(agent)}>
                  <Repeat /> Move to another account…
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onSelect={scheduleThis}>
                <CalendarPlus /> Schedule this…
              </DropdownMenuItem>
              {canCompact(agent) && agent.running && (
                <DropdownMenuItem onSelect={() => void compactContext(agent)}>
                  <Shrink /> Compact context
                  {agent.contextSize ? (
                    <span className="ml-auto pl-3 text-xs text-steel tabular">
                      {Math.round(contextRatio(agent) * 100)}%
                    </span>
                  ) : null}
                </DropdownMenuItem>
              )}
              <DropdownMenuSeparator />
              <DropdownMenuLabel>Open</DropdownMenuLabel>
              {!capability("openInEditor").available && (
                <DropdownMenuItem disabled>
                  <Code2 /> Open in editor (desktop app only)
                </DropdownMenuItem>
              )}
              {preferredEditor && (
                <DropdownMenuItem onSelect={() => void openPathInEditor(agent.cwd)}>
                  <Code2 /> Open in {preferredEditor.name}
                </DropdownMenuItem>
              )}
              {otherEditors.length > 0 && (
                <DropdownMenuSub>
                  <DropdownMenuSubTrigger>
                    <Code2 /> Open in another editor
                  </DropdownMenuSubTrigger>
                  <DropdownMenuSubContent>
                    {otherEditors.map((ed) => (
                      <DropdownMenuItem
                        key={ed.id}
                        onSelect={() => void openPathInEditor(agent.cwd, { editorId: ed.id, remember: true })}
                      >
                        {ed.name}
                      </DropdownMenuItem>
                    ))}
                  </DropdownMenuSubContent>
                </DropdownMenuSub>
              )}
              <DropdownMenuItem
                onSelect={() => void attempt("Couldn't open the folder", () => api.openPath(agent.cwd))}
              >
                <FolderOpen /> Open folder
              </DropdownMenuItem>
              {resumeCommand && (
                <DropdownMenuItem
                  onSelect={() =>
                    void attempt("Couldn't open a terminal", () =>
                      runInNewTerminal(agent.id, "Resume in CLI", ptyPayload(resumeCommand, true)),
                    )
                  }
                >
                  <SquareTerminal /> Open in terminal
                </DropdownMenuItem>
              )}
              {!tile && tight && (
                <DropdownMenuItem
                  shortcut={`${modKey}+\``}
                  onSelect={() => useUi.getState().setWorkspaceOpen(!workspaceOpen)}
                >
                  <SquareTerminal /> {workspaceOpen ? "Hide terminal panel" : "Show terminal panel"}
                  {workspaceRoom === 0 ? " (window is small)" : ""}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onSelect={() => openToolkit(undefined, agent.projectPath)}>
                <FolderCog /> Project settings…
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuLabel>Share</DropdownMenuLabel>
              <DropdownMenuItem onSelect={() => useUi.getState().setShareAgent(agent)}>
                <Radio /> Share live view…
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void exportConversation(agent)}>
                <Download /> Export conversation…
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              {agent.running && (
                <DropdownMenuItem onSelect={() => setConfirmShutdown(true)}>
                  <Power /> Shut down agent…
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onSelect={() => void archiveAgent(agent, !agent.archived)}>
                {agent.archived ? <ArchiveRestore /> : <Archive />}
                {agent.archived ? "Unarchive" : "Archive"}
              </DropdownMenuItem>
              <DropdownMenuItem danger onSelect={() => setDeleteAgent(agent)}>
                <Trash2 /> Delete…
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          {ownsPanels && (
            <span
              ref={addRef}
              aria-hidden
              className="pointer-events-none absolute right-0 top-0 h-px w-px overflow-hidden opacity-0"
            >
              <AddAgents agent={agent} showLabel={false} />
            </span>
          )}
        </div>
      </div>

      <ConfirmDialog
        open={confirmShutdown}
        onOpenChange={setConfirmShutdown}
        title="Shut down this agent?"
        description="This ends the agent's process. The session is saved: Resume brings it back with its full history. To only end the current turn, use Stop instead."
        confirmLabel="Shut down"
        danger
        onConfirm={async () => {
          setConfirmShutdown(false);
          await stopAgent(agent);
        }}
      />
    </header>
  );
}

/** The header's one labelled button, with the lines the agent's edits added and removed. */
function ReviewButton({ agentId, count, onClick }: { agentId: string; count: number; onClick: () => void }) {
  // Cached on the tool calls (see editStats): the same object until they change, so streamed text re-renders nothing.
  const { additions: added, deletions: removed } = useApp((s) =>
    editStats(agentDerived(agentId, s.items[agentId]).files, s.items[agentId], s.hasOlder[agentId]),
  );
  const files = `${count} file${count === 1 ? "" : "s"}`;
  return (
    <Tooltip content={count > 0 ? `Review the ${files} this agent changed` : "No changes yet"}>
      <button
        type="button"
        onClick={onClick}
        aria-label={count > 0 ? `All changes, ${files}` : "All changes"}
        className="m-raised inline-flex h-7 shrink-0 select-none items-center gap-1.5 rounded-lg px-2.5 text-small font-medium text-fg transition-[transform,filter] duration-150 hover:brightness-110 active:scale-[0.98] [&_svg]:size-3.5 [&_svg]:text-steel"
      >
        <GitCompare />
        All changes
        {(added > 0 || removed > 0) && (
          <span className="flex items-center gap-1.5 font-mono text-meta tabular">
            {added > 0 && <span className="text-ok">+{added}</span>}
            {removed > 0 && <span className="text-err">−{removed}</span>}
          </span>
        )}
      </button>
    </Tooltip>
  );
}

/** The status as plain coloured words beside the title. A plain idle agent says nothing, and a usage
 * limit is said once, by the limit chip. */
function QuietStatus({ view, tail }: { view: StatusView; tail: string | null }) {
  if (!headerSaysStatus(view)) return null;
  const tip = view.detail ?? tail;
  const status = (
    <span
      className="inline-flex h-6 min-w-0 max-w-[240px] items-center gap-1.5 text-small font-medium"
      style={{ color: view.dot === "stopped" ? "var(--text-2)" : view.meta.colorVar }}
    >
      <StatusDot status={view.dot} size={6} done={view.done} limited={view.limited} />
      <span className="truncate">{view.background ? view.pill : view.meta.label}</span>
    </span>
  );
  return tip ? <Tooltip content={tip}>{status}</Tooltip> : status;
}

/** What comes before the title. The project (its branch on hover), or for a helper its main agent. */
function Crumb({ agent }: { agent: Agent }) {
  const branch = agent.branch ? ` · ${agent.branch}${agent.baseBranch ? ` → ${agent.baseBranch}` : ""}` : "";
  return (
    <>
      {agent.parentId ? (
        <HelperOfLine agent={agent} />
      ) : (
        <span
          title={`${basename(agent.projectPath)}${branch}`}
          className="min-w-0 max-w-[180px] shrink-[3] truncate text-[14px] leading-5 text-muted"
        >
          {basename(agent.projectPath)}
        </span>
      )}
      <span aria-hidden className="text-[14px] leading-5 text-steel">
        /
      </span>
    </>
  );
}

/** "Rate limited. Resumes 9:25 PM": what the limit mark says on hover. */
function useLimitText(agent: Agent): string {
  const enabled = useApp((s) => s.settings?.resumeAfterLimit ?? true);
  const resumes = resumesShort(agent, enabled);
  return `Rate limited${resumes ? `. ${resumes}` : ""}`;
}

function LimitText({ agent }: { agent: Agent }) {
  return <>{useLimitText(agent)}</>;
}

/** The rate-limit chip when there is no room for words: an icon that says the same on hover and to screen readers. */
function LimitMark({ agent }: { agent: Agent }) {
  const text = useLimitText(agent);
  return (
    <Tooltip content={text}>
      <span role="img" aria-label={text} className="flex h-6 w-5 items-center justify-center text-warn">
        <Gauge className="h-3.5 w-3.5" />
      </span>
    </Tooltip>
  );
}

function Chip({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex h-7 max-w-full items-center gap-1.5 rounded-full border border-line bg-card/60 px-2 text-xs",
        className,
      )}
    >
      {children}
    </span>
  );
}

function EditableTitle({
  agent,
  editing,
  setEditing,
}: {
  agent: Agent;
  editing: boolean;
  setEditing: (v: boolean) => void;
}) {
  const [value, setValue] = useState(agent.title);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!editing) setValue(agent.title);
  }, [agent.title, editing]);

  // Each edit session ends exactly once: Enter commits, Esc cancels, blur commits only if
  // neither happened (so Esc→blur doesn't save and Enter→blur doesn't save twice).
  const settled = useRef(false);
  useEffect(() => {
    if (editing) {
      settled.current = false;
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [editing]);

  const commit = async () => {
    if (settled.current) return;
    settled.current = true;
    setEditing(false);
    const t = value.trim();
    if (t && t !== agent.title) await renameAgent(agent, t);
    else setValue(agent.title);
  };

  const cancel = () => {
    settled.current = true;
    setValue(agent.title);
    setEditing(false);
  };

  if (editing) {
    return (
      <input
        ref={inputRef}
        value={value}
        aria-label="Agent title"
        onChange={(e) => setValue(e.target.value)}
        onBlur={() => void commit()}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (e.key === "Enter") {
            e.preventDefault();
            void commit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            cancel();
          }
        }}
        className="-ml-1.5 h-6 w-full rounded-md border border-accent/50 bg-base/60 px-1.5 text-[16px] font-semibold tracking-tight text-fg focus:outline-none focus:ring-3 focus:ring-accent/15 minimal:text-[14.5px]"
      />
    );
  }
  return (
    <button
      type="button"
      onClick={() => setEditing(true)}
      title={agent.title}
      className="group relative -ml-1.5 flex h-6 w-[calc(100%+6px)] items-center rounded-md px-1.5 text-left transition-colors hover:bg-raised/60 minimal:w-auto minimal:min-w-0"
    >
      <h1 className="truncate text-[15.5px] font-semibold leading-snug tracking-[-0.015em] text-fg minimal:text-[14.5px] minimal:leading-5">
        {agent.title}
      </h1>
      {/* Floats over the end of the row: the title keeps the room it would have given the icon. */}
      <span
        aria-hidden
        className="pointer-events-none absolute inset-y-0 right-0 flex items-center rounded-r-md bg-raised pl-1 pr-1.5 text-steel opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
      >
        <Pencil className="h-3.5 w-3.5" />
      </span>
    </button>
  );
}

/** "Hand off" submenu of the More menu: a quick critique from another account, or with instructions. */
function HandoffSub({ agent, onCustom }: { agent: Agent; onCustom: () => void }) {
  const accounts = useApp((s) => s.accounts);
  const openAgent = useUi((s) => s.openAgent);
  const customAgents = useApp((s) => s.settings?.customAgents ?? EMPTY_CUSTOM);
  const others = accounts.filter((a) => a.id !== agent.accountId && a.status?.loggedIn !== false);
  const customs = customAgents.filter((c) => c.enabled && c.id !== agent.customAgentId);
  const instruction = `Review the work done so far on "${agent.title}" and give a critical second opinion. Point out bugs, risks and simpler alternatives.`;

  const quick = async (provider: Provider, accountId: string, customAgentId: string | null) => {
    const created = await attempt("Hand-off failed", () =>
      api.handoffAgent(agent.id, provider, accountId, instruction, customAgentId),
    );
    if (created) openAgent(created.id);
  };

  return (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <ArrowRightLeft /> Hand off
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent>
        <DropdownMenuLabel>Ask another agent</DropdownMenuLabel>
        {others.slice(0, 5).map((a) => (
          <DropdownMenuItem key={a.id} onSelect={() => void quick(a.provider, a.id, null)}>
            <ProviderGlyph provider={a.provider} size="xs" />
            <span className="truncate">Ask {PROVIDERS[a.provider].short}</span>
            <span className="ml-auto truncate pl-3 text-xs text-steel">{a.name}</span>
          </DropdownMenuItem>
        ))}
        {customs.slice(0, 3).map((c) => (
          <DropdownMenuItem key={c.id} onSelect={() => void quick("custom", CUSTOM_ACCOUNT_ID, c.id)}>
            <ProviderGlyph provider="custom" customAgentId={c.id} size="xs" />
            <span className="truncate">Ask {c.name}</span>
            <span className="ml-auto truncate pl-3 text-xs text-steel">ACP</span>
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onCustom}>
          <ArrowRightLeft /> Hand off with instructions…
        </DropdownMenuItem>
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  );
}

export const AgentHeader = memo(AgentHeaderImpl);
