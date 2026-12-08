import { ArrowDown } from "lucide-react";
import { useVirtualizer } from "@tanstack/react-virtual";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Agent, TimelineItem } from "@/lib/types";
import { cn, isEditableTarget, isMac } from "@/lib/utils";
import { useIdentity } from "@/hooks/useIdentity";
import { useMinimal } from "@/hooks/useLook";
import { useScrollFade } from "@/hooks/useScrollFade";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { ErrorBoundary } from "../ui/ErrorBoundary";
import { Spinner } from "../ui/misc";
import { Skeleton } from "../ui/skeleton";
import {
  AgentMessage,
  NoticeBanner,
  PermissionCard,
  PlanCard,
  ThoughtBlock,
  ToolCallCard,
  TurnHeader,
  UserBubble,
} from "./items";
import { ActivityGroup } from "./ActivityGroup";
import { finalAnswers, groupActivity, replyThoughts } from "./activityGroups";
import {
  ANCHOR_GAP,
  PROMPT_SENT_EVENT,
  ANCHOR_SETTLE_MS,
  anchorPad,
  anchorSettled,
  anchorsPrompt,
  heldTop,
  jumpLabel,
  type PromptSent,
  releasedPad,
  sentRecently,
  promptAfter,
  sendSurvives,
  sentStamp,
} from "./anchor";
import { UNFOLLOW_EVENT, messageRole } from "./collapse";
import { stitchMessages } from "./messageFlow";
import { clearHighlights, FindBar, findTargetEl, firstMatchIn, highlightMatches } from "./FindBar";
import { conversationKey, FindTargetContext, findMatches, holdsFindTarget, stepUserRow } from "./findInConversation";
import { dialogOpen, inTerminal } from "@/hooks/useGlobalShortcuts";
import { SubagentCard } from "./SubagentCard";
import { WorkflowCard } from "./WorkflowCard";
import { useRunningSubagentCount, useSubagentRuns } from "../agent/useSubagents";
import { useHeld, WAITING_HOLD_MS } from "@/hooks/useHeld";
import { LiveStatus } from "./LiveStatus";
import { isBackgroundLaunch, isBusy } from "@/lib/agents";
import { backgroundActive, backgroundShort, tasksRunning } from "@/lib/background";
import { useBackground, useBackgroundStore } from "@/store/background";
import { shouldShowThinking, turnEndOf, turnStart, waitingStatus } from "./thinking";
import { EverythingFinishedLine, TurnEndLine } from "./TurnEndLine";
import { TurnSummaryCard, TurnSummaryLine } from "./TurnSummaryCard";
import { latestTurnPromptId, turnPromptByItemId } from "./turnCheckpoint";
import { applyFolds, foldHolding, turnFolds, type FoldedRows, type TurnFold } from "./turnFold";
import { WorkedLine } from "./WorkedLine";
import { QuestionCard, questionCardSelector } from "./QuestionCard";
import { isPlanApproval } from "@/lib/planApproval";
import { PlanApprovalCard } from "./PlanApprovalCard";
import { latestPending, usePermissionKeys } from "./usePermissionKeys";
import { latestPendingQuestion } from "@/lib/question";
import { midTurnAwaiting } from "@/lib/sendNow";
import { markdownPictureCount, picturesHeight } from "@/lib/pictureSize";

/** Within this distance of the bottom counts as "following" the stream. */
const STICK_THRESHOLD = 24;
/** Page older items in when scrolled this close to the top. */
const LOAD_OLDER_PX = 600;

/** Rough height by kind, refined by measurement once a row renders. `minimal`: the Minimal look's row sizes. */
function estimateSize(it: TimelineItem | undefined, messageChars?: number, minimal = false): number {
  if (!it) return 60;
  if (minimal) {
    // Airier around your message, one 28px line per step, and a file list instead of chips.
    if (it.kind === "user_message") return 81 + Math.min(240, Math.floor(it.text.length / 90) * 23);
    if (it.kind === "tool_call" && !it.subagent && !it.images?.length) return 32;
    if (it.kind === "turn_summary") return 64 + Math.min(it.files.length, 5) * 30;
  }
  switch (it.kind) {
    case "user_message":
      // Attached pictures: one row of 88px thumbnails.
      return 72 + Math.min(240, Math.floor(it.text.length / 90) * 22) + (it.attachments?.length ? 94 : 0);
    case "agent_message":
      // Pictures: a row up to 420px tall, and each markdown picture up to 320px in its frame (see items.tsx).
      return (
        (it.text ? 60 + Math.min(900, Math.floor((messageChars ?? it.text.length) / 80) * 24) : 30) +
        (it.images?.length ? picturesHeight(it.images, 420) : 0) +
        Math.min(4, markdownPictureCount(it.text)) * 350
      );
    case "thought":
      return 34;
    case "tool_call":
      return it.subagent ? 150 : it.images?.length ? 70 + picturesHeight(it.images, 320) : 48;
    case "permission":
      return it.resolution === null ? (it.plan ? 520 : 220) : 48;
    case "question":
      return it.resolution === null ? 120 + it.fields.length * 150 : 48 + it.fields.length * 22;
    case "plan":
      return 60 + it.entries.length * 24;
    case "notice":
      return 46;
    case "turn_summary":
      return 190;
    default:
      return 60;
  }
}

export function Timeline({
  agent,
  items,
  loading,
  focused = true,
  footer,
}: {
  agent: Agent;
  items: TimelineItem[] | undefined;
  loading: boolean;
  /** This pane has the keyboard (side by side, only one does): card keys act here alone. */
  focused?: boolean;
  footer?: ReactNode;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  useScrollFade(scrollRef);
  const [atBottom, setAtBottom] = useState(true);
  const [hasNew, setHasNew] = useState(false);
  const stick = useRef(true);
  const lastTop = useRef(0);
  const lastCount = useRef(0);
  const lastTotal = useRef(0);
  const hasOlder = useApp((s) => s.hasOlder[agent.id] ?? false);
  const olderLoading = useApp((s) => s.olderLoading[agent.id] ?? false);
  const olderError = useApp((s) => s.olderError[agent.id]);

  // Only re-render rows when fields they actually use change (not on every cost/token bump).
  const stableAgent = useStableAgent(agent);
  const list = items ?? NO_ITEMS;
  // The view (which items are top-level rows, sub-agent nesting) only depends on structure,
  // so it's recomputed when items are added/removed, not on every streamed delta.
  // Attribution counts too: the adapter often streams a sub-agent's call before it knows the
  // parent, then names it in a later update; the call must move into its card right away.
  let attributed = 0;
  for (const it of list) if (it.kind === "tool_call" && it.parentToolCallId) attributed++;
  // Only waiting on sub-agents: stray calls fold into one quiet row under a fixed waiting line.
  // Not while an approval is pending: the approval card is the call to action then.
  // Sticky: the count can dip to 0 for a moment between a background sub-agent's turns; the line
  // stays for WAITING_HOLD_MS after the last counted one, and shows while the agent itself is idle.
  const runningSubagents = useHeld(useRunningSubagentCount(agent.id), 0, WAITING_HOLD_MS);
  // The turn is over but a workflow / background commands / sub-agents are not.
  const bg = useBackground(agent.id);
  // Background commands and helpers Claude Code still runs after the turn: the same waiting line.
  const waiting =
    (runningSubagents > 0 && waitingStatus(agent.status)) || (agent.status === "idle" && tasksRunning(bg) > 0);
  const bgRunningIds = useBackgroundRunning(agent.id);
  // While sub-agents run, a brand-new unattributed call is usually a sub-agent's, named a moment
  // later: held back briefly so it goes straight into its card instead of flashing in the chat.
  const unattributed = useUnattributedHold(list, waiting);
  // Folding depends only on what the items are (see `groupActivity`), never on what is on screen or on
  // whether the agent is waiting, so rows never flip between folded and open under the reader.
  const structureKey = `${list.length}:${list[0]?.id ?? ""}:${list[list.length - 1]?.id ?? ""}:${attributed}:${[...unattributed].join(",")}`;
  // Keyed on structure on purpose: it reads the current list, but deltas never change the structure.
  const view = useMemo(() => buildView(list, unattributed), [structureKey]);
  const turnPrompts = useMemo(() => turnPromptByItemId(list), [structureKey]);
  const latestPromptId = useMemo(() => latestTurnPromptId(list), [structureKey]);
  // A turn split into several "Worked" lines (by notes or pictures) offers its turn diff on the first only.
  const turnDiffFolds = useMemo(() => {
    const out = new Set<string>();
    let prompt: string | null | undefined;
    for (const f of view.folds) {
      const id = list[f.first]?.id;
      if (!id) continue;
      const p = turnPrompts.get(id) ?? null;
      if (p !== prompt) out.add(id);
      prompt = p;
    }
    return out;
  }, [view, turnPrompts]);
  const childrenOf = useResolvedLists(view.children, list, isToolItem);
  const groupItems = useResolvedLists(view.groups, list);
  // Runs of consecutive agent messages (one continuous text), resolved to the current items.
  const runItems = useResolvedLists(view.runs, list);

  // Expanded activity groups, keyed by group id (kept here so it survives row virtualization).
  const [openGroups, setOpenGroups] = useState<ReadonlySet<string>>(new Set());
  useLayoutEffect(() => setOpenGroups(new Set()), [agent.id]);
  // The live status line's running-sub-agents list, collapsed by default.
  const [subagentsOpen, setSubagentsOpen] = useState(false);
  useLayoutEffect(() => setSubagentsOpen(false), [agent.id]);
  const toggleSubagents = useCallback(() => setSubagentsOpen((v) => !v), []);
  const toggleGroup = useCallback((id: string) => {
    setOpenGroups((s) => {
      const n = new Set(s);
      if (!n.delete(id)) n.add(id);
      return n;
    });
  }, []);

  // Minimal look: a finished turn's steps fold into one "Worked for 4m 02s" line (see turnFold.ts).
  // The folds the reader opened are kept here, keyed by the fold's first item, like the groups above.
  const minimal = useMinimal();
  const [openFolds, setOpenFolds] = useState<ReadonlySet<string>>(new Set());
  useLayoutEffect(() => setOpenFolds(new Set()), [agent.id]);
  // The latest turn shows its steps live. A "working" status that lands before the next prompt's own
  // item must not unfold the turn that just rested: it runs once something was added to it.
  const restKey = `${agent.id}:${list.length}:${list[list.length - 1]?.id ?? ""}`;
  const restedAt = useRef<string | null>(null);
  const busy = isBusy(agent);
  if (!busy) restedAt.current = restKey;
  const latestRunning = busy && restedAt.current !== restKey;
  // A turn that ends while the reader is scrolled up stays open: nothing folds under them.
  const [wasRunning, setWasRunning] = useState(latestRunning);
  if (wasRunning !== latestRunning) {
    setWasRunning(latestRunning);
    const ended = latestRunning || !minimal || stick.current ? [] : view.folds.filter((f) => f.latest);
    if (ended.length) setOpenFolds((s) => new Set([...s, ...ended.map((f) => list[f.first].id)]));
  }
  const folded = useMemo<FoldedRows | null>(
    () =>
      minimal ? applyFolds(view.top, view.folds, (first) => openFolds.has(list[first]?.id ?? ""), latestRunning) : null,
    // Like the view, it reads the current list but only depends on its structure.
    [view, minimal, openFolds, latestRunning],
  );
  const rows = folded ? folded.rows : view.top;
  const foldItems = useResolvedLists(minimal ? view.foldMembers : NO_LISTS, list);
  const foldOpenedAt = useRef(-Infinity);
  const toggleFold = useCallback(
    (id: string) => {
      const n = new Set(openFolds);
      if (!n.delete(id)) {
        n.add(id);
        foldOpenedAt.current = performance.now();
        // The steps open downward from the line the reader clicked: following the stream must not pull it away.
        stick.current = false;
        setAtBottom(false);
      }
      setOpenFolds(n);
    },
    [openFolds],
  );

  // The prompt held near the top while its reply is short (see anchor.ts), and the spacer that makes room.
  const anchorId = useRef<string | null>(null);
  const lastRowId = useRef<string | undefined>(undefined);
  const spacerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const listElRef = useRef<HTMLDivElement>(null);
  const anchorInputs = useRef({ rows, list });
  anchorInputs.current = { rows, list };
  const virtRef = useRef<{
    measurementsCache: { start: number }[];
    getVirtualItems: () => { index: number; end: number }[];
  } | null>(null);
  // A row on screen once the anchor let go, and where it was in the content: see heldTop.
  const viewRow = useRef<{ el: Element; at: number } | null>(null);
  // Whether the agent is on a turn, for callbacks that outlive the render.
  const liveRef = useRef(false);
  // On a turn: an approval asked mid-turn (needs_permission) is still the same turn.
  const onTurn = agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission";
  liveRef.current = onTurn;
  // A turn surely running (a "starting" agent may be warming up, with no turn yet: see sendSurvives).
  const turnRef = useRef(false);
  turnRef.current = agent.status === "working" || agent.status === "needs_permission";
  const statusRef = useRef(agent.status);
  statusRef.current = agent.status;
  // When you last sent a prompt from this pane (only such a prompt is anchored, see anchorsPrompt), and
  // whether the agent was starting then.
  const sentAt = useRef<number | null>(null);
  const sentStarting = useRef(false);
  // When the prompt was anchored, and when the agent last went off a turn (null while on one): see anchorSettled.
  const anchoredAt = useRef(0);
  const offTurnAt = useRef<number | null>(null);
  // Size the spacer so the bottom of the conversation is the anchored prompt's place. Reads refs only, so
  // it can run from the virtualizer and resize observers. Once the reply fills the view the spacer is gone and
  // the view follows the end, but the anchor holds until you scroll or send again: steps that fold when the
  // turn ends must not pull the prompt down. With no anchor the spacer is the room still on screen (see
  // releasedPad), so nothing jumps.
  const syncAnchor = useCallback(() => {
    const el = scrollRef.current;
    const spacer = spacerRef.current;
    const content = contentRef.current;
    if (!el || !spacer || !content) return;
    // Nothing anchored and no room left over: no layout to read (this runs as content streams).
    if (!anchorId.current && !spacer.style.height) return;
    const current = spacer.offsetHeight;
    const elTop = el.getBoundingClientRect().top;
    const top = elTop - el.scrollTop;
    // Where the content ends, in the scroller's coordinates (scrollHeight never drops below the viewport).
    const contentEnd = content.getBoundingClientRect().bottom - top;
    let pad: number | null = null;
    const id = anchorId.current;
    const listEl = listElRef.current;
    if (id && listEl) {
      const { rows, list } = anchorInputs.current;
      const row = rows.findIndex((r) => list[r]?.id === id);
      const start = row < 0 ? undefined : virtRef.current?.measurementsCache[row]?.start;
      if (start === undefined) anchorId.current = null;
      else {
        const listTop = listEl.getBoundingClientRect().top - top;
        pad = anchorPad(listTop + start - ANCHOR_GAP, el.clientHeight, contentEnd);
        // Its turn is over and settled, and the reply fills the view: let go, nothing moves.
        if (anchorSettled(pad, offTurnAt.current, anchoredAt.current, performance.now())) anchorId.current = null;
      }
    }
    if (pad !== null) {
      if (pad !== current) spacer.style.height = pad ? `${pad}px` : "";
      viewRow.current = null;
      return;
    }
    // Content that shrank under a view at the end (a turn's steps folding) has already pulled it up: put it back,
    // unless it shrank above what is on screen (that moved too).
    const row = viewRow.current;
    const shift = row?.el.isConnected ? row.el.getBoundingClientRect().top - top - row.at : 0;
    const at = heldTop(el.scrollTop, lastTop.current, el.scrollHeight - el.clientHeight, shift);
    pad = releasedPad(at, el.clientHeight, contentEnd);
    if (pad !== current) spacer.style.height = pad ? `${pad}px` : "";
    if (at !== el.scrollTop) el.scrollTop = at;
    // Remember a row on screen for next time, while there is room to keep.
    const v = pad ? virtRef.current?.getVirtualItems().find((x) => x.end > at) : undefined;
    const rowEl = v && listEl?.querySelector(`[data-index="${v.index}"]`);
    viewRow.current = rowEl ? { el: rowEl, at: rowEl.getBoundingClientRect().top - elTop + el.scrollTop } : null;
  }, []);
  // The anchor lets go (you scrolled, another prompt took over): the spacer goes as soon as it is off screen.
  const releaseAnchor = useCallback(() => {
    // Where it held the view is where the view is meant to be (see heldTop).
    if (anchorId.current && scrollRef.current) lastTop.current = scrollRef.current.scrollTop;
    anchorId.current = null;
    syncAnchor();
  }, [syncAnchor]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => {
      const it = list[rows[i]];
      // A closed fold is its one line, whatever its first step is; an open one adds that line.
      const fold = folded?.heads.has(rows[i]) ? WORKED_LINE_PX : 0;
      if (fold && !folded?.steps.has(rows[i])) return fold;
      const g = it && groupItems.get(it.id);
      if (g) return fold + (openGroups.has(it.id) ? 60 + g.length * (minimal ? 32 : 48) : minimal ? 32 : 48);
      const run = it && runItems.get(it.id);
      if (run && it?.kind === "agent_message") return fold + estimateSize(it, runLength(run), minimal);
      return fold + estimateSize(it, undefined, minimal);
    },
    getItemKey: (i) => list[rows[i]]?.id ?? i,
    overscan: 6,
    paddingStart: 16,
    paddingEnd: 8,
    // Stick to the bottom while content streams in; otherwise flag new activity.
    onChange: (inst) => {
      const total = inst.getTotalSize();
      if (total === lastTotal.current) return;
      const grew = total > lastTotal.current;
      lastTotal.current = total;
      const el = scrollRef.current;
      if (!el) return;
      syncAnchor();
      if (stick.current) el.scrollTop = el.scrollHeight;
      // (Steps the reader just unfolded are not new activity, and neither are rows re-measuring, a picture
      // loading say, while the agent is idle: only a working agent's growing reply is.)
      else if (grew && liveRef.current && performance.now() - foldOpenedAt.current > 500) setHasNew(true);
    },
  });

  virtRef.current = virtualizer;

  // Rows re-measure (and the thinking line / footer resize) after the virtualizer's onChange has
  // already pinned: its scrollHeight was still the old one then. Re-pin whenever the content grows.
  useEffect(() => {
    const content = contentRef.current;
    const scroller = scrollRef.current;
    if (!content || !scroller || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      const el = scrollRef.current;
      syncAnchor();
      if (el && stick.current && el.scrollHeight - el.scrollTop - el.clientHeight > 1) el.scrollTop = el.scrollHeight;
    });
    ro.observe(content);
    // The window or a panel resizing changes how much room the anchored prompt needs below it.
    ro.observe(scroller);
    return () => ro.disconnect();
  }, [syncAnchor]);

  // A row asks to stop following the stream (the reader expanded a long message under them).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const release = () => {
      stick.current = false;
      setAtBottom(false);
    };
    el.addEventListener(UNFOLLOW_EVENT, release);
    return () => el.removeEventListener(UNFOLLOW_EVENT, release);
  }, []);

  const scrollToBottom = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    // Size the room under an anchored prompt first: scrollHeight must already be the anchored place.
    syncAnchor();
    el.scrollTop = el.scrollHeight;
    // A second pass after measurement settles.
    requestAnimationFrame(() => {
      if (!scrollRef.current || !stick.current) return;
      syncAnchor();
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    });
  }, [syncAnchor]);

  // Reset when switching agents.
  useLayoutEffect(() => {
    anchorId.current = null;
    sentAt.current = null;
    lastRowId.current = undefined;
    if (spacerRef.current) spacerRef.current.style.height = "";
    stick.current = true;
    setAtBottom(true);
    setHasNew(false);
    lastCount.current = 0;
    lastTotal.current = 0;
    scrollToBottom();
  }, [agent.id, scrollToBottom]);

  // You sent a prompt while reading above: back to the end, so it anchors near the top as it lands.
  useEffect(() => {
    const onSent = (e: Event) => {
      const sent = (e as CustomEvent<PromptSent>).detail;
      if (sent?.agentId !== agent.id) return;
      sentAt.current = sentStamp(sentAt.current, sent, turnRef.current, performance.now());
      sentStarting.current = statusRef.current === "starting";
      if (stick.current || sent.failed) return;
      stick.current = true;
      setAtBottom(true);
      setHasNew(false);
      scrollToBottom();
    };
    window.addEventListener(PROMPT_SENT_EVENT, onSent);
    return () => window.removeEventListener(PROMPT_SENT_EVENT, onSent);
  }, [agent.id, scrollToBottom]);

  // Counted before folding (the same rows in Classic): opening a fold is not new activity.
  const rowCount = view.top.length;
  const newestRow = view.top.length ? list[view.top[view.top.length - 1]] : undefined;
  useLayoutEffect(() => {
    const n = rowCount;
    if (n !== lastCount.current) {
      // A prompt that starts a turn, added at the end (not a page of older items, not the first load):
      // move it near the top and let the reply grow under it.
      const added = lastCount.current > 0 && n > lastCount.current && newestRow?.id !== lastRowId.current;
      // Something else landed first after a send while starting: the send queued behind a turn.
      if (added && !sendSurvives(sentStarting.current, newestRow)) sentAt.current = null;
      if (added && anchorsPrompt(newestRow, stick.current && sentRecently(sentAt.current, performance.now()))) {
        anchorId.current = newestRow?.id ?? null;
        anchoredAt.current = performance.now();
        syncAnchor();
      } else if (added && anchorId.current && promptAfter(list, anchorId.current)) {
        // Another prompt took over (queued, from the phone, scheduled): it is not held, and neither is this one.
        releaseAnchor();
      }
      // The prompt you sent has landed (anchored or not, say mid-turn): a later queued or phone prompt must
      // not borrow its send.
      if (added && newestRow?.kind === "user_message") sentAt.current = null;
      if (stick.current) scrollToBottom();
      else if (n > lastCount.current) setHasNew(true);
      lastCount.current = n;
    }
    lastRowId.current = newestRow?.id;
  }, [rowCount, newestRow?.id, scrollToBottom, syncAnchor, releaseAnchor]);

  // Scroll to an item another part of the UI asked for (a sub-agent's card), once its row exists.
  const revealTarget = useUi((s) => (s.revealTarget?.agentId === agent.id ? s.revealTarget : null));
  const [flashId, setFlashId] = useState<string | null>(null);
  useLayoutEffect(() => {
    if (!revealTarget || (loading && !items)) return;
    const idxOf = new Map<string, number>();
    list.forEach((it, i) => idxOf.set(it.id, i));
    let at = idxOf.get(revealTarget.itemId);
    // Climb out of nested sub-agents to the top-level card.
    for (let guard = 0; at !== undefined && guard < 8; guard++) {
      const it = list[at];
      const parent =
        it.kind === "tool_call" && it.parentToolCallId ? view.parentIdx.get(it.parentToolCallId) : undefined;
      if (parent === undefined) break;
      at = parent;
    }
    // In a run of steps (open it, it may be collapsed) or a run of messages: the row that holds it.
    let head = at;
    let group: string | undefined;
    if (at !== undefined) {
      const target = at;
      for (const [id, idxs] of view.groups) {
        if (!idxs.includes(target)) continue;
        group = id;
        head = idxs[0];
        break;
      }
      if (group === undefined && !view.top.includes(target)) {
        for (const idxs of view.runs.values()) {
          if (idxs.includes(target)) {
            head = idxs[0];
            break;
          }
        }
      }
    }
    // Folded away with its finished turn: open the fold, then come back for the row.
    const fold = head === undefined || !folded ? null : foldHolding(folded, head);
    if (fold !== null) {
      setOpenFolds((s) => new Set(s).add(list[fold].id));
      return;
    }
    if (group !== undefined && !openGroups.has(group)) setOpenGroups((s) => new Set(s).add(group));
    const row = head === undefined ? -1 : rows.indexOf(head);
    useUi.getState().clearRevealTarget();
    if (row < 0) return;
    stick.current = false;
    setAtBottom(false);
    virtualizer.scrollToIndex(row, { align: "center" });
    setFlashId(list[at as number].id);
    // Measurement can shift rows after the first jump; settle on the target again.
    requestAnimationFrame(() => virtualizer.scrollToIndex(row, { align: "center" }));
  }, [revealTarget, rows, list, items, loading, view, virtualizer, folded, openGroups]);

  // Find in conversation (Ctrl+F) and jumping between your messages (Alt+Shift+Up / Down), in the pane
  // that has the keyboard.
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findIndex, setFindIndex] = useState(-1);
  // Where the keyboard was before Find opened (usually the composer): Esc goes back there.
  const findReturn = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    setFindOpen(false);
    setFindQuery("");
    setFindIndex(-1);
    findReturn.current = null;
  }, [agent.id]);
  const matches = useMemo(() => (findOpen ? findMatches(list, findQuery) : []), [findOpen, list, findQuery]);
  const matchesRef = useRef(matches);
  matchesRef.current = matches;
  // A new query starts at the latest match (the reader is usually at the end); stepping wraps around.
  useEffect(() => {
    if (!findOpen) return;
    const t = setTimeout(() => {
      const n = matchesRef.current.length;
      setFindIndex(n - 1);
      if (n > 0) useUi.getState().revealItem(agent.id, matchesRef.current[n - 1]);
    }, 150);
    return () => clearTimeout(t);
  }, [findOpen, findQuery, agent.id]);
  const stepFind = useCallback(
    (dir: -1 | 1) => {
      const n = matches.length;
      if (n === 0) return;
      const next = (((findIndex < 0 ? (dir > 0 ? -1 : 0) : findIndex) + dir) % n + n) % n;
      setFindIndex(next);
      useUi.getState().revealItem(agent.id, matches[next]);
    },
    [matches, findIndex, agent.id],
  );
  const closeFind = useCallback(() => {
    setFindOpen(false);
    clearHighlights(agent.id);
    const back = findReturn.current;
    findReturn.current = null;
    if (back?.isConnected && !back.closest("[role=search]")) back.focus({ preventScroll: true });
    else scrollRef.current?.focus({ preventScroll: true });
  }, [agent.id]);
  // The item holding the current match: folded content that holds it opens (see FindTargetContext).
  const findTarget = findOpen && findIndex >= 0 ? (matches[findIndex] ?? null) : null;
  const findContext = useMemo(
    () => (findTarget ? { id: findTarget, query: findQuery } : null),
    [findTarget, findQuery],
  );
  // Marks follow what is on screen: re-mark when rows render (virtualized) or the query changes.
  useEffect(() => {
    const root = contentRef.current;
    if (!findOpen || !root) return;
    const owner = agent.id;
    let frame = 0;
    const mark = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => highlightMatches(root, findQuery, owner));
    };
    mark();
    const mo = new MutationObserver(mark);
    mo.observe(root, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["data-find-target"],
    });
    return () => {
      cancelAnimationFrame(frame);
      mo.disconnect();
      clearHighlights(owner);
    };
  }, [findOpen, findQuery, agent.id]);
  // Bring the matched words themselves into view: the row is centred first, but a long message's match
  // can sit far below its middle (and only shows once its fold opens). Settles over a few frames.
  useEffect(() => {
    if (!findTarget) return;
    let frame = 0;
    let tries = 0;
    let steady = 0;
    const settle = () => {
      const root = contentRef.current;
      const el = scrollRef.current;
      if (!root || !el) return;
      const range = firstMatchIn(findTargetEl(root), findQuery);
      if (range) {
        const r = range.getBoundingClientRect();
        const box = el.getBoundingClientRect();
        if (r.height > 0 && (r.top < box.top + 48 || r.bottom > box.bottom - 48)) {
          steady = 0;
          stick.current = false;
          virtualizer.scrollToOffset(Math.max(0, el.scrollTop + r.top - box.top - el.clientHeight / 2));
        } else if (++steady >= 3) return;
      }
      if (tries++ < 40) frame = requestAnimationFrame(settle);
    };
    frame = requestAnimationFrame(settle);
    return () => cancelAnimationFrame(frame);
  }, [findTarget, findQuery, virtualizer]);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const listRef = useRef(list);
  listRef.current = list;
  useEffect(() => {
    if (!focused) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || dialogOpen() || inTerminal(e.target)) return;
      const key = conversationKey(e, isMac, isEditableTarget(e.target));
      if (key === "find") {
        e.preventDefault();
        const active = document.activeElement;
        if (active instanceof HTMLElement && active !== document.body && !active.closest("[role=search]"))
          findReturn.current = active;
        setFindOpen(true);
        requestAnimationFrame(() => {
          const input = scrollRef.current?.parentElement?.querySelector<HTMLInputElement>("[data-find-input]");
          input?.focus();
          input?.select();
        });
        return;
      }
      // (Alt+Up / Alt+Down alone step between agents: see useGlobalShortcuts.)
      if (key === "prev-message" || key === "next-message") {
        const el = scrollRef.current;
        if (!el) return;
        const rowsNow = rowsRef.current;
        const curList = listRef.current;
        const userRows: number[] = [];
        rowsNow.forEach((idx, r) => {
          if (curList[idx]?.kind === "user_message") userRows.push(r);
        });
        const top = el.scrollTop + 24;
        const atTop = virtualizer.getVirtualItems().find((v) => v.end > top);
        const up = key === "prev-message";
        // A message cut off at the top counts as above: going up lands on its start first.
        const current = (atTop?.index ?? 0) + (up && atTop && atTop.start < el.scrollTop - 8 ? 1 : 0);
        const target = stepUserRow(userRows, current, up ? -1 : 1);
        e.preventDefault();
        if (target === null) return;
        stick.current = false;
        setAtBottom(false);
        markIntent();
        virtualizer.scrollToIndex(target, { align: "start" });
        requestAnimationFrame(() => virtualizer.scrollToIndex(target, { align: "start" }));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [focused, virtualizer]);
  useEffect(() => {
    if (!flashId) return;
    const t = setTimeout(() => setFlashId(null), 1600);
    return () => clearTimeout(t);
  }, [flashId]);

  // Paging up: remember the first visible row and keep it in place once older items land.
  const anchor = useRef<{ id: string; offset: number } | null>(null);
  const requestOlder = useCallback(
    (retry = false) => {
      const el = scrollRef.current;
      // After a failure the scroll handler stays quiet; the retry row is the way back in.
      if (!el || !hasOlder || olderLoading || (olderError && !retry)) return;
      const first = virtualizer.getVirtualItems().find((v) => v.end > el.scrollTop);
      const id = first ? list[rows[first.index]]?.id : undefined;
      if (id && first) anchor.current = { id, offset: first.start - el.scrollTop };
      void useApp.getState().loadOlder(agent.id);
    },
    [agent.id, hasOlder, olderLoading, olderError, list, rows, virtualizer],
  );

  // A loaded page that doesn't fill the viewport can't be scrolled, so no scroll event would ask for
  // more: keep paging in until the content overflows. Once per oldest item, so a page that adds
  // nothing (or a failure, which sets olderError) can't loop.
  const filledFor = useRef<string | undefined>(undefined);
  const firstId = list[0]?.id;
  useEffect(() => {
    if (!hasOlder || olderLoading || olderError || !firstId || filledFor.current === firstId) return;
    const frame = requestAnimationFrame(() => {
      const el = scrollRef.current;
      // The content itself, not scrollHeight: an anchored prompt's spacer is room, not conversation.
      const content = contentRef.current;
      if (!el || !content || content.offsetHeight > el.clientHeight) return;
      filledFor.current = firstId;
      anchor.current = null;
      void useApp.getState().loadOlder(agent.id);
    });
    return () => cancelAnimationFrame(frame);
  }, [agent.id, hasOlder, olderLoading, olderError, firstId, rows.length]);

  // Only a prepend uses it: an item appended while the page loads (the first item is the same) must not.
  const prependedFrom = useRef(firstId);
  useLayoutEffect(() => {
    const a = anchor.current;
    const el = scrollRef.current;
    const prepended = prependedFrom.current !== firstId;
    prependedFrom.current = firstId;
    if (!a || !el || !prepended) return;
    const idx = rows.findIndex((r) => list[r]?.id === a.id);
    if (idx < 0) return;
    anchor.current = null;
    const [offset] = virtualizer.getOffsetForIndex(idx, "start") ?? [0];
    el.scrollTop = Math.max(0, offset - a.offset);
    // Runs when older items were prepended (structure changed).
  }, [structureKey]);

  // An older-page load that finishes without prepending (empty page or error) leaves a stale anchor.
  const wasLoadingOlder = useRef(false);
  useEffect(() => {
    if (wasLoadingOlder.current && !olderLoading) {
      // Let the prepend's layout effect run first (it consumes the anchor); otherwise drop it.
      const t = setTimeout(() => (anchor.current = null), 0);
      wasLoadingOlder.current = olderLoading;
      return () => clearTimeout(t);
    }
    wasLoadingOlder.current = olderLoading;
  }, [olderLoading]);

  // Scroll-ups only unstick when the user caused them (the virtualizer also nudges scrollTop
  // when rows measure smaller than estimated; that must not stop following the stream).
  const userIntentAt = useRef(0);
  const markIntent = () => {
    userIntentAt.current = performance.now();
  };
  const onKeyDownScroll = (e: React.KeyboardEvent) => {
    if (["ArrowUp", "PageUp", "Home", "ArrowDown", "PageDown", "End", " "].includes(e.key)) markIntent();
  };
  const onWheel = (e: React.WheelEvent) => {
    markIntent();
    // Scrolling up stops following at once — unless a nested scroller under the pointer (command
    // output, code block, wide table) takes the wheel and the conversation doesn't move at all.
    const el = scrollRef.current;
    // (Nothing to do when the conversation can't scroll up: no scroll event would ever clear it.)
    if (e.deltaY < 0 && el && el.scrollTop > 0 && !nestedScrollTakes(e.target, el, e.deltaY)) {
      stick.current = false;
      setAtBottom(false);
      releaseAnchor();
    }
  };

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const bottom = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_THRESHOLD;
    // A user scroll up stops following, even within the threshold.
    const byUser = performance.now() - userIntentAt.current < 400;
    if (!byUser && stick.current && !bottom) {
      // Layout shifted under us while following: stay pinned.
      el.scrollTop = el.scrollHeight;
      lastTop.current = el.scrollTop;
      return;
    }
    const movedUp = byUser && el.scrollTop < lastTop.current - 2;
    lastTop.current = el.scrollTop;
    // Scrolling lets the anchor go, and drops whatever room below has gone off screen.
    if (movedUp) anchorId.current = null;
    if (byUser) syncAnchor();
    stick.current = bottom && !movedUp;
    if (stick.current !== atBottom) setAtBottom(stick.current);
    if (stick.current) setHasNew(false);
    if (el.scrollTop < LOAD_OLDER_PX) requestOlder();
  };

  const live = agent.status === "working" || agent.status === "starting";
  // (The anchor holds through the end of the turn, a cancel or an error: the end line, the steps folding and
  // the composer settling all change the layout after the status does. Scrolling, a new prompt, another
  // agent, or the turn's end once settled with the reply filling the view (see anchorSettled) lets it go.)
  useEffect(() => {
    if (onTurn) {
      offTurnAt.current = null;
      return;
    }
    offTurnAt.current = performance.now();
    const t = setTimeout(syncAnchor, ANCHOR_SETTLE_MS + 50);
    return () => clearTimeout(t);
  }, [agent.status, onTurn, syncAnchor]);
  const lastId = list[list.length - 1]?.id;
  const lastPrompt = view.lastPromptIdx !== null ? (list[view.lastPromptIdx] ?? null) : null;
  // Messages sent mid-turn that the agent hasn't answered yet get a quiet note, only while it is still on the turn.
  const midTurnWaiting = useMemo(
    () =>
      agent.running &&
      (agent.status === "working" || agent.status === "needs_permission" || agent.status === "starting")
        ? midTurnAwaiting(list)
        : NO_IDS,
    [list, agent.running, agent.status],
  );

  // "Deny with reason" editor for a request (opened by the card button or Shift+N).
  const [reasonFor, setReasonFor] = useState<string | null>(null);
  useEffect(() => setReasonFor(null), [agent.id]);
  usePermissionKeys(agent, items, setReasonFor, focused);
  const pendingId = (focused && latestPending(items)?.requestId) || null;
  const questionId = (focused && latestPendingQuestion(items)?.requestId) || null;

  // A pending question taller than the viewport opens with its top in view (sticking to the bottom
  // would cut off the header and the first question, which is where the keys act). Following the
  // stream resumes once it's answered.
  const pendingQuestion = latestPendingQuestion(items)?.requestId ?? null;
  const heldForQuestion = useRef(false);
  useEffect(() => {
    if (!pendingQuestion) {
      if (heldForQuestion.current) {
        heldForQuestion.current = false;
        stick.current = true;
        setAtBottom(true);
        scrollToBottom();
      }
      return;
    }
    if (!stick.current) return;
    let frame = 0;
    let tries = 0;
    const place = () => {
      const el = scrollRef.current;
      const card = el?.querySelector<HTMLElement>(questionCardSelector(pendingQuestion));
      if (!el || !card) {
        // The row mounts and measures a frame or two after the item arrives.
        if (tries++ < 12) frame = requestAnimationFrame(place);
        return;
      }
      if (card.offsetHeight <= el.clientHeight - 24) return;
      const top = card.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop;
      heldForQuestion.current = true;
      stick.current = false;
      setAtBottom(false);
      el.scrollTop = Math.max(0, top - 12);
      lastTop.current = el.scrollTop;
    };
    frame = requestAnimationFrame(place);
    return () => cancelAnimationFrame(frame);
  }, [pendingQuestion, agent.id, scrollToBottom]);

  // Stable per-request callbacks so permission cards don't re-render on every frame.
  const reasonHandlers = useRef(new Map<string, (open: boolean) => void>());
  const reasonHandler = useCallback((requestId: string) => {
    let fn = reasonHandlers.current.get(requestId);
    if (!fn) {
      fn = (open: boolean) => setReasonFor(open ? requestId : null);
      reasonHandlers.current.set(requestId, fn);
    }
    return fn;
  }, []);

  const virtualRows = virtualizer.getVirtualItems();

  // Live status line: the one place that says what a busy agent is doing right now.
  // The timeline's last row, folded away or not (the same row in Classic).
  const lastRow = view.top.length ? list[view.top[view.top.length - 1]] : undefined;
  const lastRowRun = lastRow && runItems.get(lastRow.id);
  const lastRowItem = lastRowRun ? lastRowRun[lastRowRun.length - 1] : lastRow;
  const messageSettled = useQuietFor(
    lastRowItem?.kind === "agent_message" ? `${lastRowItem.id}:${lastRowItem.text.length}` : null,
    MESSAGE_SETTLE_MS,
  );
  const showThinking = !(loading && !items) && (waiting || shouldShowThinking(agent.status, lastRowItem));
  const ended = !loading && !showThinking ? turnEndOf(agent.status, list, lastRowItem, agent.lastActivityAt) : null;
  // "Done" would overstate it while background work runs.
  const bgNote = backgroundActive(bg) ? backgroundShort(bg) : null;
  const turnEnd = ended && bgNote && ended.tone === "done" ? { ...ended, label: "Turn finished", note: bgNote } : ended;
  // All of it ended after the turn did (this session): a calm closing line, until the next turn.
  const everythingAt = useBackgroundStore((s) => s.finishedAt[agent.id]);
  const everything = !bgNote && agent.status === "idle" && everythingAt !== undefined;
  const fallbackStart = useRef(Date.now());
  useLayoutEffect(() => {
    if (!showThinking) fallbackStart.current = Date.now();
  }, [showThinking]);
  // Keep it in view when it appears while following the stream.
  useLayoutEffect(() => {
    if ((showThinking || turnEnd) && stick.current) scrollToBottom();
  }, [showThinking, turnEnd, scrollToBottom]);

  return (
    <div data-agent-id={agent.id} className="@container relative flex min-h-0 flex-1 flex-col">
      <LiveAnnouncer agent={agent} items={items} />
      {findOpen && (
        <FindBar
          query={findQuery}
          onQuery={setFindQuery}
          index={findIndex}
          count={matches.length}
          onStep={stepFind}
          onClose={closeFind}
          partial={hasOlder}
        />
      )}
      {olderError && !olderLoading && (
        <div
          role="alert"
          className="absolute left-1/2 top-2 z-10 flex h-7 bg-card -translate-x-1/2 items-center gap-2 rounded-full border border-line-strong px-3 text-meta text-muted shadow-md"
        >
          Couldn't load earlier messages.
          <button type="button" onClick={() => requestOlder(true)} className="font-medium text-accent hover:underline">
            Retry
          </button>
        </div>
      )}
      {olderLoading && (
        <div
          role="status"
          className="pointer-events-none absolute left-1/2 top-2 z-10 flex h-7 bg-card -translate-x-1/2 items-center gap-1.5 rounded-full border border-line-strong px-3 text-meta text-muted shadow-md"
        >
          <Spinner className="h-3 w-3" /> Loading earlier messages…
        </div>
      )}
      <div
        ref={scrollRef}
        onScroll={onScroll}
        onWheel={onWheel}
        onTouchMove={markIntent}
        onPointerDown={markIntent}
        onKeyDown={onKeyDownScroll}
        data-timeline-scroll=""
        // Focusable, so PageUp, PageDown, Space and the arrow keys scroll a reply that holds no control.
        tabIndex={0}
        role="region"
        aria-label="Conversation"
        className="scroll-fade min-h-0 flex-1 overflow-y-auto [overflow-anchor:none] focus-visible:[outline-offset:-2px]"
        aria-busy={live}
      >
        <div ref={contentRef} className="tl-col mx-auto w-full max-w-[780px] px-3.5 pb-6 @lg:px-6">
          <FindTargetContext.Provider value={findContext}>
            {loading && !items ? (
              <div className="pt-4">
                <TimelineSkeleton />
              </div>
            ) : (
              <div
                ref={listElRef}
                role="list"
                aria-label="Conversation"
                className="relative w-full"
                style={{ height: virtualizer.getTotalSize() }}
              >
                {virtualRows.map((v) => {
                  const it = list[rows[v.index]];
                  if (!it) return null;
                  const prev = v.index > 0 ? list[rows[v.index - 1]] : undefined;
                  const group = groupItems.get(it.id);
                  const turnStart = startsAgentTurn(it, prev, hasOlder);
                  const run = runItems.get(it.id);
                  const tailId = run ? run[run.length - 1].id : it.id;
                  // Minimal: the first step of a finished turn carries its "Worked for…" line; closed, it is only that line.
                  const fold = folded?.heads.get(rows[v.index]);
                  const step = !!folded?.steps.has(rows[v.index]);
                  const spacing = spacingFor(
                    it,
                    prev,
                    !!group,
                    !!prev && groupItems.has(prev.id),
                    view.finalIds.has(it.id),
                  );
                  const content = group ? (
                    <ActivityGroup
                      groupId={it.id}
                      items={group}
                      agent={stableAgent}
                      live={live && !waiting && group[group.length - 1].id === lastId}
                      agentLive={stableAgent.running && stableAgent.status !== "interrupted"}
                      open={openGroups.has(it.id)}
                      onToggle={toggleGroup}
                    />
                  ) : (
                    renderItem(it, {
                      agent: stableAgent,
                      prev,
                      liveTail: live && tailId === lastId,
                      parts: run,
                      view,
                      childrenOf,
                      bgRunningIds,
                      lastPrompt: lastPrompt?.kind === "user_message" ? lastPrompt : null,
                      midTurnWaiting,
                      pendingId,
                      questionId,
                      reasonFor,
                      reasonHandler,
                      turnPromptId: turnPrompts.get(it.id) ?? null,
                    })
                  );
                  return (
                    <div
                      key={v.key}
                      role="listitem"
                      data-index={v.index}
                      data-find-target={holdsFindTarget(findTarget, it.id, group) ? "" : undefined}
                      ref={virtualizer.measureElement}
                      className={cn(
                        "absolute left-0 top-0 w-full",
                        fold ? !step && "pb-2.5" : !step && spacing,
                        flashId === it.id && "[&>*]:rounded-xl [&>*]:ring-2 [&>*]:ring-accent/50",
                      )}
                      style={{ transform: `translateY(${v.start}px)` }}
                    >
                      <ErrorBoundary resetKey={group ?? it} fallback={() => <RowFailed />}>
                        {turnStart && !minimal && <TurnHeader agent={stableAgent} ts={it.ts} />}
                        {fold && (
                          <WorkedLine
                            foldId={it.id}
                            items={foldItems.get(it.id) ?? NO_ITEMS}
                            durationMs={fold.durationMs}
                            open={step}
                            onToggle={toggleFold}
                            agentId={stableAgent.id}
                            turnPromptId={turnDiffFolds.has(it.id) ? (turnPrompts.get(it.id) ?? null) : null}
                          />
                        )}
                        {step ? (
                          // An open fold's steps hang off one rule; the spacing sits inside it so the rule has no gaps.
                          <div className={cn("ml-1.5 border-l border-line pl-3.5", fold && "mt-1.5", spacing)}>
                            {content}
                          </div>
                        ) : (
                          !fold && content
                        )}
                      </ErrorBoundary>
                    </div>
                  );
                })}
              </div>
            )}
          </FindTargetContext.Provider>
          {showThinking && (
            <LiveStatus
              agent={agent}
              items={list}
              since={turnStart(list, fallbackStart.current)}
              messageSettled={messageSettled}
              open={subagentsOpen}
              onToggle={toggleSubagents}
            />
          )}
          {turnEnd && (
            <TurnEndLine
              end={turnEnd}
              lastActivityAt={agent.lastActivityAt}
              agentId={stableAgent.id}
              turnPromptId={latestPromptId}
            />
          )}
          {everything && !showThinking && <EverythingFinishedLine />}
          {footer}
        </div>
        {/* Room for an anchored prompt to sit near the top while its reply is short (see anchor.ts). */}
        <div ref={spacerRef} aria-hidden className="shrink-0" />
      </div>
      {/* Floats over the conversation instead of taking layout space: a strip that shrinks the
          scroller when it appears leaves the bottom 44px out of reach of the "at bottom" check, so
          it would never go away. Only shown while scrolled up, so it never hides the last lines.
          Centred under the conversation in a wide pane (like the reading column); a corner pill in a narrow
          one, so it stays clear of the cards' own controls, like a question's options.
          It says when something new arrived and how many messages wait their turn. */}
      {!atBottom && (
        <div className="pointer-events-none absolute inset-x-0 bottom-3 z-10 flex justify-end px-3.5 @lg:px-6 @2xl:justify-center">
          <JumpToLatest
            hasNew={hasNew}
            queued={agent.queue?.length ?? 0}
            onJump={() => {
              stick.current = true;
              setHasNew(false);
              setAtBottom(true);
              scrollToBottom();
            }}
          />
        </div>
      )}
    </div>
  );
}

/** Back to the end of the conversation (and following it again). */
function JumpToLatest({ hasNew, queued, onJump }: { hasNew: boolean; queued: number; onJump: () => void }) {
  const label = jumpLabel(hasNew, queued);
  return (
    <button
      type="button"
      onClick={onJump}
      aria-label={label}
      title={label}
      className={cn(
        // Narrow panes (grid tiles) get a round icon button that covers as little of the text as it can.
        "tl-jump pointer-events-auto flex h-8 min-w-8 items-center justify-center gap-2 rounded-full border bg-card px-2 @md:pl-3 @md:pr-2.5 text-caption font-medium text-fg shadow-md shadow-black/30 transition-colors hover:border-line-strong focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/60",
        hasNew ? "border-accent/40" : "border-line",
      )}
    >
      {hasNew && <span aria-hidden className="h-1.5 w-1.5 rounded-full bg-accent" />}
      <span className="hidden @md:inline">Jump to latest</span>
      {queued > 0 && (
        <span className="font-normal tabular-nums text-steel">
          <span className="hidden @md:inline">· </span>
          {queued}
          <span className="hidden @md:inline"> queued</span>
        </span>
      )}
      <ArrowDown aria-hidden className="h-3.5 w-3.5 text-muted" />
    </button>
  );
}

/** An agent message that stopped growing this long ago is done; the model is on its next step. */
const MESSAGE_SETTLE_MS = 1500;

/** True once `key` (null = not watching) has stayed the same for `ms`. */
function useQuietFor(key: string | null, ms: number): boolean {
  const [quietKey, setQuietKey] = useState<string | null>(null);
  useEffect(() => {
    if (key === null) return;
    const t = setTimeout(() => setQuietKey(key), ms);
    return () => clearTimeout(t);
  }, [key, ms]);
  return key !== null && quietKey === key;
}

/** Same object while the fields timeline rows read are unchanged. */
function useStableAgent(agent: Agent): Agent {
  const ref = useRef(agent);
  const a = ref.current;
  if (
    a.id !== agent.id ||
    a.provider !== agent.provider ||
    a.customAgentId !== agent.customAgentId ||
    a.status !== agent.status ||
    a.running !== agent.running ||
    a.worktree !== agent.worktree ||
    a.branch !== agent.branch ||
    a.baseBranch !== agent.baseBranch ||
    a.title !== agent.title ||
    a.accountId !== agent.accountId ||
    a.rateLimited !== agent.rateLimited
  ) {
    ref.current = agent;
  }
  return ref.current;
}

/** Quiet one-line rows (traces): tight to each other, so a run of them reads as one block. */
function isTrace(it: TimelineItem, isGroup: boolean): boolean {
  return isGroup || it.kind === "thought" || (it.kind === "tool_call" && !it.subagent);
}

/**
 * One vertical rhythm, in padding (so it's part of the measured row height): 12px between blocks
 * of a turn, 24px between turns, 4px between trace rows.
 */
function spacingFor(
  it: TimelineItem,
  prev: TimelineItem | undefined,
  isGroup: boolean,
  prevIsGroup: boolean,
  isAnswer = false,
): string {
  const trace = isTrace(it, isGroup);
  // Minimal: your message gets more air (26px above, 20px below).
  const base = trace ? "pb-1" : it.kind === "user_message" ? "pb-3 minimal:pb-5" : "pb-3";
  if (!prev) return base;
  if (it.kind === "user_message") return cn(base, "pt-3 minimal:pt-3.5");
  // The answer that closes a turn of work sets itself apart from the steps above it.
  if (isAnswer && it.kind === "agent_message" && (prev.kind === "tool_call" || isTrace(prev, prevIsGroup)))
    return cn(base, "pt-4");
  // After a trace row (always 4px below it), a non-trace row needs the rest of 12px.
  if (!trace && isTrace(prev, prevIsGroup)) return cn(base, "pt-2");
  return base;
}

/** First visible row of an agent turn (right after the user's message): carries the avatar + name header. */
function startsAgentTurn(it: TimelineItem, prev: TimelineItem | undefined, hasOlder: boolean): boolean {
  if (it.kind === "user_message" || it.kind === "notice" || it.kind === "turn_summary") return false;
  return prev ? prev.kind === "user_message" : !hasOlder;
}

type ToolItem = Extract<TimelineItem, { kind: "tool_call" }>;
type UserItem = Extract<TimelineItem, { kind: "user_message" }>;

/** Indices into the timeline (so streamed item updates need no rebuild). */
interface TimelineView {
  /** Top-level rows (sub-agent children are nested in their card). */
  top: number[];
  /** Collapsed activity runs: member indices keyed by the group id (its first item's id). */
  groups: Map<string, number[]>;
  /** Child call indices per sub-agent toolCallId (any depth). */
  children: Map<string, number[]>;
  /** Index of each sub-agent call by its toolCallId. */
  parentIdx: Map<string, number>;
  /** Runs of consecutive agent messages (one continuous text): member indices keyed by the first item's id. */
  runs: Map<string, number[]>;
  /** Item ids of each turn's closing agent message (others are interim narration). */
  finalIds: Set<string>;
  /** Thoughts that answer a message sent while the agent worked: shown open (see `replyThoughts`). */
  replyIds: Set<string>;
  /** The closing message of the latest turn that has one. */
  lastFinalId: string | null;
  /** Tool calls, thoughts or approvals follow `lastFinalId` in its turn (so, while the turn runs, it is a working note). */
  trailingActivity: boolean;
  lastSummaryId: string | null;
  lastErrorId: string | null;
  lastPromptIdx: number | null;
  /** Runs of steps a finished turn folds in the Minimal look (see turnFold.ts). */
  folds: TurnFold[];
  /** Each fold's steps (group members included): indices keyed by the first item's id. */
  foldMembers: Map<string, number[]>;
}

const NO_ITEMS: TimelineItem[] = [];
const NO_LISTS = new Map<string, number[]>();
/** Height of a fold's "Worked for…" line with the gap under it (see WorkedLine). */
const WORKED_LINE_PX = 44;

function runLength(run: TimelineItem[]): number {
  let n = 0;
  for (const p of run) if (p.kind === "agent_message") n += p.text.length;
  return n;
}
const NO_IDS: ReadonlySet<string> = new Set();

/** Whether an element between `target` and `root` can still scroll vertically by `deltaY`. */
export function nestedScrollTakes(target: EventTarget | null, root: HTMLElement | null, deltaY: number): boolean {
  for (let el = target instanceof Element ? target : null; el && el !== root; el = el.parentElement) {
    if (!(el instanceof HTMLElement) || el.scrollHeight <= el.clientHeight + 1) continue;
    const overflow = getComputedStyle(el).overflowY;
    if (overflow !== "auto" && overflow !== "scroll") continue;
    if (deltaY < 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1) return true;
  }
  return false;
}

/** How long a new top-level tool call may wait for its sub-agent attribution (see Timeline). */
export const ATTRIBUTION_GRACE_MS = 5000;

/** Ids of tool calls still within their attribution grace (re-renders as each one expires). */
export function heldUnattributed(items: TimelineItem[], waiting: boolean, now: number): string[] {
  if (!waiting) return [];
  const out: string[] = [];
  for (const it of items) {
    if (it.kind !== "tool_call" || it.subagent || it.parentToolCallId) continue;
    // A timestamp from the future (clock skew) can't be judged: never hold it for longer than the grace.
    const age = now - it.ts;
    if (age < ATTRIBUTION_GRACE_MS && age > -ATTRIBUTION_GRACE_MS) out.push(it.id);
  }
  return out;
}

function useUnattributedHold(items: TimelineItem[], waiting: boolean): ReadonlySet<string> {
  const [now, setNow] = useState(() => Date.now());
  const held = heldUnattributed(items, waiting, Date.now());
  const key = held.join(",");
  useEffect(() => {
    if (!held.length) return;
    // Wake when the oldest held call's grace ends.
    const byId = new Map(items.map((it) => [it.id, it.ts]));
    const next = Math.min(...held.map((id) => (byId.get(id) ?? now) + ATTRIBUTION_GRACE_MS));
    // Never sleep longer than the grace itself.
    const t = setTimeout(
      () => setNow(Date.now()),
      Math.min(ATTRIBUTION_GRACE_MS + 50, Math.max(50, next - Date.now() + 20)),
    );
    return () => clearTimeout(t);
  }, [key, now]);
  return useMemo(() => new Set(held), [key]);
}

function buildView(items: TimelineItem[], hold: ReadonlySet<string> = new Set()): TimelineView {
  const parents = new Set<string>();
  const parentIdx = new Map<string, number>();
  items.forEach((it, i) => {
    if (it.kind === "tool_call" && it.subagent) {
      parents.add(it.toolCallId);
      parentIdx.set(it.toolCallId, i);
    }
  });
  const children = new Map<string, number[]>();
  let lastSummaryId: string | null = null;
  let lastErrorId: string | null = null;
  let lastPromptIdx: number | null = null;
  const top: number[] = [];
  items.forEach((it, i) => {
    // Children render inside their sub-agent card; orphans stay at top level.
    if (it.kind === "tool_call" && it.parentToolCallId && parents.has(it.parentToolCallId)) {
      const list = children.get(it.parentToolCallId) ?? [];
      list.push(i);
      children.set(it.parentToolCallId, list);
      return;
    }
    if (hold.has(it.id)) return;
    if (it.kind === "turn_summary") lastSummaryId = it.id;
    if (it.kind === "notice" && it.level === "error") lastErrorId = it.id;
    if (it.kind === "user_message") {
      lastPromptIdx = i;
      lastErrorId = null;
    }
    top.push(i);
  });
  const grouped = groupActivity(items, top);
  const groups = new Map<string, number[]>();
  for (const [first, idxs] of grouped.groups) groups.set(items[first].id, idxs);
  // Messages that touch (nothing shown between them) read as one text.
  const stitched = stitchMessages(items, grouped.rows);
  const runs = new Map<string, number[]>();
  for (const [first, idxs] of stitched.runs) runs.set(items[first].id, idxs);
  const finalIds = new Set<string>();
  let lastFinalId: string | null = null;
  const finals = finalAnswers(items, stitched.rows);
  const replyIds = new Set([...replyThoughts(items, stitched.rows)].map((i) => items[i].id));
  const folds = turnFolds(items, stitched.rows, finals);
  const foldMembers = new Map<string, number[]>();
  for (const f of folds)
    foldMembers.set(
      items[f.first].id,
      f.rows.flatMap((r) => grouped.groups.get(r) ?? [r]),
    );
  for (const i of finals) {
    finalIds.add(items[i].id);
    // Rows are in order and so are the answers' indices.
    lastFinalId = items[i].id;
  }
  let trailingActivity = false;
  if (lastFinalId) {
    const at = stitched.rows.findIndex((i) => items[i].id === lastFinalId);
    for (const i of stitched.rows.slice(at + 1)) {
      const k = items[i].kind;
      if (k === "user_message") {
        trailingActivity = false;
        break;
      }
      if (k === "tool_call" || k === "thought" || k === "permission") trailingActivity = true;
    }
  }
  return {
    top: stitched.rows,
    groups,
    children,
    parentIdx,
    runs,
    finalIds,
    replyIds,
    lastFinalId,
    trailingActivity,
    lastSummaryId,
    lastErrorId,
    lastPromptIdx,
    folds,
    foldMembers,
  };
}

function sameList<T>(a: T[] | undefined, b: T[]): boolean {
  if (!a || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

function isToolItem(it: TimelineItem): it is ToolItem {
  return it.kind === "tool_call";
}

/**
 * Index lists (sub-agent children, activity groups) resolved to the current item objects. The map
 * keeps its identity (and each list too) while nothing inside changed, so memoized cards skip re-rendering.
 */
function useResolvedLists<T extends TimelineItem = TimelineItem>(
  src: Map<string, number[]>,
  items: TimelineItem[],
  keep?: (it: TimelineItem) => it is T,
): Map<string, T[]> {
  const prev = useRef<Map<string, T[]>>(new Map());
  if (src.size === 0) {
    if (prev.current.size) prev.current = new Map();
    return prev.current;
  }
  const old = prev.current;
  // Nothing changed (the usual case while text streams elsewhere): compare in place, allocate nothing.
  let same = src.size === old.size;
  if (same) {
    scan: for (const [k, idxs] of src) {
      const cur = old.get(k);
      if (!cur) {
        same = false;
        break;
      }
      let at = 0;
      for (const i of idxs) {
        const it = items[i];
        if (!it || (keep && !keep(it))) continue;
        if (cur[at++] !== it) {
          same = false;
          break scan;
        }
      }
      if (at !== cur.length) {
        same = false;
        break;
      }
    }
  }
  if (same) return old;
  const next = new Map<string, T[]>();
  for (const [k, idxs] of src) {
    const resolved: T[] = [];
    for (const i of idxs) {
      const it = items[i];
      if (it && (!keep || keep(it))) resolved.push(it as T);
    }
    const prevList = old.get(k);
    next.set(k, prevList && sameList(prevList, resolved) ? prevList : resolved);
  }
  prev.current = next;
  return next;
}

/** toolCallIds of background sub-agents currently counted as running (same rule as the counts). */
function useBackgroundRunning(agentId: string): ReadonlySet<string> {
  const runs = useSubagentRuns(agentId);
  return useMemo(
    () => new Set(runs.filter((r) => r.state === "running" && r.background).map((r) => r.toolCallId)),
    [runs],
  );
}

function renderItem(
  it: TimelineItem,
  ctx: {
    agent: Agent;
    prev: TimelineItem | undefined;
    liveTail: boolean;
    /** Pieces of a run of consecutive agent messages starting at this item. */
    parts: TimelineItem[] | undefined;
    view: TimelineView;
    childrenOf: Map<string, ToolItem[]>;
    bgRunningIds: ReadonlySet<string>;
    lastPrompt: UserItem | null;
    midTurnWaiting: ReadonlySet<string>;
    pendingId: string | null;
    questionId: string | null;
    reasonFor: string | null;
    reasonHandler: (requestId: string) => (open: boolean) => void;
    turnPromptId: string | null;
  },
) {
  const { agent, liveTail, view } = ctx;
  const agentLive = agent.running && agent.status !== "interrupted";
  switch (it.kind) {
    case "user_message":
      return <UserBubble item={it} awaiting={ctx.midTurnWaiting.has(it.id)} />;
    case "agent_message": {
      const turnOpen = agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission";
      return (
        <AgentMessage
          item={it}
          parts={ctx.parts}
          agent={agent}
          role={messageRole({
            final: view.finalIds.has(it.id),
            latest: it.id === view.lastFinalId,
            trailingActivity: view.trailingActivity,
            turnOpen,
          })}
          turnOpen={turnOpen}
          streaming={liveTail}
          retryPrompt={it.id === view.lastFinalId ? ctx.lastPrompt : null}
        />
      );
    }
    case "thought":
      return <ThoughtBlock item={it} live={liveTail} agentId={agent.id} reply={view.replyIds.has(it.id)} />;
    case "tool_call":
      if (it.subagent?.workflow) return <WorkflowCard item={it} agentId={agent.id} />;
      if (it.subagent) {
        // Same rule as the sub-agent counts: a background sub-agent's call completes at launch but
        // it keeps running while subagentRuns counts it.
        const bgRunning = isBackgroundLaunch(it) && it.status === "completed" && ctx.bgRunningIds.has(it.toolCallId);
        return (
          <SubagentCard
            item={it}
            childrenOf={ctx.childrenOf}
            agentId={agent.id}
            agentLive={agentLive}
            bgRunning={bgRunning}
            bgRunningIds={ctx.bgRunningIds}
          />
        );
      }
      return <ToolCallCard item={it} agentId={agent.id} agentLive={agentLive} />;
    case "permission":
      if (isPlanApproval(it))
        return (
          <PlanApprovalCard
            item={it}
            agent={agent}
            keyboard={it.requestId === ctx.pendingId}
            reasonOpen={ctx.reasonFor === it.requestId}
            onReasonOpenChange={ctx.reasonHandler(it.requestId)}
          />
        );
      return (
        <PermissionCard
          item={it}
          agent={agent}
          keyboard={it.requestId === ctx.pendingId}
          reasonOpen={ctx.reasonFor === it.requestId}
          onReasonOpenChange={ctx.reasonHandler(it.requestId)}
        />
      );
    case "question":
      return <QuestionCard item={it} agent={agent} keyboard={it.requestId === ctx.questionId} />;
    case "plan":
      return <PlanCard item={it} />;
    case "notice":
      return <NoticeBanner item={it} agent={agent} lastPrompt={ctx.lastPrompt} isLatest={it.id === view.lastErrorId} />;
    case "turn_summary":
      return it.id === view.lastSummaryId ? (
        <TurnSummaryCard item={it} agent={agent} turnPromptId={ctx.turnPromptId} />
      ) : (
        <TurnSummaryLine item={it} agent={agent} turnPromptId={ctx.turnPromptId} />
      );
    default:
      return null;
  }
}

/** Stands in for one row that could not be drawn (an item with unexpected contents); the rest of the conversation stays. */
function RowFailed() {
  return (
    <div role="alert" className="rounded-lg border border-line px-3 py-2 text-caption text-steel">
      This item couldn't be displayed.
    </div>
  );
}

/** Placeholder shaped like a conversation: a prompt bubble, a reply, a few tool rows, another reply. */
function TimelineSkeleton() {
  return (
    <div className="space-y-7 pt-2" role="status" aria-label="Loading conversation">
      <div className="flex justify-end">
        <div className="w-[58%] space-y-2 rounded-2xl rounded-br-md border border-line bg-card/40 px-4 py-3">
          <Skeleton className="h-3 w-[92%]" />
          <Skeleton className="h-3 w-[56%]" />
        </div>
      </div>
      <div className="space-y-2.5">
        <div className="flex items-center gap-2">
          <Skeleton className="h-5 w-5 rounded-full" />
          <Skeleton className="h-3 w-20" />
        </div>
        <Skeleton className="h-3 w-[94%]" />
        <Skeleton className="h-3 w-[82%]" />
        <Skeleton className="h-3 w-[66%]" />
      </div>
      <div className="space-y-1.5">
        {["w-[42%]", "w-[31%]", "w-[50%]"].map((w) => (
          <div key={w} className="flex h-9 items-center gap-2.5 rounded-xl border border-line bg-card/30 px-3">
            <Skeleton className="h-4 w-4 rounded-md" />
            <Skeleton className={cn("h-3", w)} />
            <Skeleton className="ml-auto h-3 w-9" />
          </div>
        ))}
      </div>
      <div className="space-y-2.5">
        <Skeleton className="h-3 w-[88%]" />
        <Skeleton className="h-3 w-[72%]" />
      </div>
    </div>
  );
}

/**
 * What a screen reader is told when a new timeline item arrives. Tool calls are not announced: a working
 * agent makes dozens, and each would queue behind the last.
 */
export function announcementFor(kind: TimelineItem["kind"] | undefined, name: string, title: string): string | null {
  if (kind === "agent_message") return `${name} replied`;
  if (kind === "permission") return `${name} needs approval: ${title}`;
  if (kind === "question") return `${name} asks: ${title}`;
  return null;
}

/**
 * Screen-reader announcements for new items and status changes only. The timeline
 * itself isn't a live region (streaming deltas would be read out character by character).
 */
function LiveAnnouncer({ agent, items }: { agent: Agent; items: TimelineItem[] | undefined }) {
  const [message, setMessage] = useState("");
  const name = useIdentity(agent.provider, agent.customAgentId).short;
  const lastId = items?.[items.length - 1]?.id;
  const lastKind = items?.[items.length - 1]?.kind;
  const lastTitle = (() => {
    const it = items?.[items.length - 1];
    return it && it.kind === "permission" ? it.title : it?.kind === "question" ? it.message : "";
  })();
  const seen = useRef<string | undefined>(lastId);
  const status = useRef(agent.status);

  useEffect(() => {
    if (lastId && lastId !== seen.current) {
      seen.current = lastId;
      const said = announcementFor(lastKind, name, lastTitle);
      if (said) setMessage(said);
    }
  }, [lastId, lastKind, lastTitle, name]);

  useEffect(() => {
    if (agent.status === status.current) return;
    status.current = agent.status;
    if (agent.status === "idle") setMessage(`${name} finished`);
    else if (agent.status === "error") setMessage(`${name} stopped with an error`);
  }, [agent.status, name]);

  return (
    <div className="sr-only" role="status" aria-live="polite">
      {message}
    </div>
  );
}
