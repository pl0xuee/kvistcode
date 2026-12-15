import { ArrowUp, BookText, X, ChevronDown, FileText, GitFork, ListPlus, Play, RotateCcw, Square } from "lucide-react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { cancelTurn, resumeAgent } from "@/lib/actions";
import { api } from "@/lib/api";
import { canStartHelper, decideBusySend, type BusyIntent } from "@/lib/helpers";
import { restoreDraft } from "@/lib/draftRestore";
import { QueueRecall } from "@/lib/queueRecall";
import { isSlashCommand } from "@/lib/sendNow";
import { commandRank, expandCommandShortcut } from "@/lib/slashCommands";
import type { Agent, SlashCommand, Attachment } from "@/lib/types";
import { cn, errorMessage, modKey } from "@/lib/utils";
import { useDebounced } from "@/hooks/useDebounced";
import { useElementWidth } from "@/hooks/useElementWidth";
import { useIdentity } from "@/hooks/useIdentity";
import { useMinimal } from "@/hooks/useLook";
import { useAttachments } from "@/hooks/useAttachments";
import { latestPendingQuestion } from "@/lib/question";
import { latestPending } from "../timeline/usePermissionKeys";
import { useApp } from "@/store/app";
import { useSideChat } from "@/store/sideChat";
import { useUi } from "@/store/ui";
import { parseBtwCommand } from "../timeline/turnCheckpoint";
import {
  caretOnFirstLine,
  caretOnLastLine,
  isBigPaste,
  nextPasteId,
  lineCount,
  sentHistory,
  sizeLabel,
  withPastes,
  type BigPaste,
} from "@/lib/composerExtras";
import {
  getDraft,
  getDraftAttachments,
  getDraftPastes,
  onAttachmentsInsert,
  onDraftInsert,
  onUnsentReturned,
  returnUnsent,
  setDraft,
  setDraftPastes,
  type Unsent,
} from "./drafts";
import { AttachButton, DropOverlay } from "../AttachControls";
import { ComposerVoiceButtons } from "../voice/ComposerVoiceButtons";
import { AttachmentStrip } from "../AttachmentStrip";
import { TemplatePicker } from "../TemplatePicker";
import { Button } from "../ui/button";
import { useIsDone } from "@/store/completion";
import { useBackground } from "@/store/background";
import { backgroundNote } from "@/lib/background";
import { Kbd } from "../ui/kbd";
import { Tooltip } from "../ui/tooltip";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "../ui/menu";
import { ConfigOverflowMenu, ConfigSelect, pairModelEffort } from "./ConfigSelect";
import { HelperSelect, HelperSubmenu, hasHelperChoice } from "./HelperSelect";
import { plainConfigOptions } from "./composerModes";
import { PinnedDock } from "./PinnedDock";
import { SideChatDock } from "./SideChatDock";
import { useToolbarFit } from "./toolbarFit";
import { announcePromptSent } from "../timeline/anchor";

const BUILTIN_COMMANDS: readonly SlashCommand[] = [
  {
    name: "btw",
    description: "Ask a quick read-only side question without interrupting the current turn",
    hint: "<question>",
  },
];

const ESC_ARM_MS = 1500;
/** The textarea sizes itself to its text in CSS (`field-sizing: content`); otherwise the layout effect measures. */
const FIELD_SIZING =
  typeof CSS !== "undefined" && typeof CSS.supports === "function" && CSS.supports("field-sizing", "content");

/** IME composition in progress (WebKit reports keyCode 229 and may not set isComposing). */
function composing(e: React.KeyboardEvent): boolean {
  return e.nativeEvent.isComposing || e.keyCode === 229;
}

interface Suggestion {
  key: string;
  label: React.ReactNode;
  detail?: React.ReactNode;
}

/** "@src/au" right before the caret -> "src/au"; null when not typing a mention. */
function mentionQuery(text: string, caret: number): string | null {
  const m = /(^|\s)@([^\s@]*)$/.exec(text.slice(0, caret));
  return m ? m[2] : null;
}

/** "/rev" -> "rev"; null when the text isn't a bare command being typed. */
function slashQuery(text: string): string | null {
  const m = /^\/(\S*)$/.exec(text);
  return m ? m[1].toLowerCase() : null;
}

function ComposerImpl({
  agent,
  focused = true,
  compact = false,
}: {
  agent: Agent;
  focused?: boolean;
  compact?: boolean;
}) {
  const [text, setText] = useState(() => getDraft(agent.id));
  // Latest text for async callbacks (queue Edit resolves after an await).
  const textRef = useRef(text);
  textRef.current = text;
  const [escArmed, setEscArmed] = useState(false);
  const escTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [sending, setSending] = useState(false);
  const [hint, setHint] = useState<{ prefix: string; hint: string } | null>(null);
  const [slashIndex, setSlashIndex] = useState(0);
  const [slashDismissed, setSlashDismissed] = useState(false);
  const [caret, setCaret] = useState(0);
  // Results tagged with the query they answer, so a fast Enter never picks a stale file.
  const [files, setFiles] = useState<{ query: string; list: string[] }>({ query: "", list: [] });
  const attach = useAttachments(getDraftAttachments(agent.id), agent.id);
  const [pastes, setPastesRaw] = useState<BigPaste[]>(() => getDraftPastes(agent.id));
  const pastesRef = useRef(pastes);
  pastesRef.current = pastes;
  const setPastes = (next: BigPaste[]) => {
    pastesRef.current = next;
    setDraftPastes(agent.id, next);
    setPastesRaw(next);
  };
  // Up/Down through what you sent: the entry shown now (null = not browsing). Read at key time, never subscribed.
  const histIdx = useRef<number | null>(null);
  // Queued messages taken back with Up (the queue in the store catches up later).
  const recall = useRef<QueueRecall>(null);
  recall.current ??= new QueueRecall();
  // Measured outside the padding that `tight` picks, so the padding can't feed back into the width:
  // content-box measuring made a pane 544-568px wide flip between the two paddings every frame.
  // `width` stays the content width at the roomy padding (2 × 24px), so the breakpoints below hold.
  const [wrapRef, outerWidth] = useElementWidth<HTMLDivElement>("border");
  const width = outerWidth > 0 ? Math.max(1, outerWidth - 48) : 0;
  const minimal = useMinimal();
  // The shortcut hints need about 520px; in a narrow tile they would be cut off mid-word.
  const roomForHints = width === 0 || width >= 520;
  // The ⏎ / ⇧⏎ hint shows while you type, not on an empty composer.
  const keyHints = roomForHints && text.length > 0;
  // Floating things anchored bottom-right (toasts, the voice assistant panel) sit above the
  // composer via --composer-clear, so they never cover Send / Queue / Stop.
  useLayoutEffect(() => {
    const el = wrapRef.current;
    if (!el || !focused) return;
    const root = document.documentElement;
    const set = () =>
      root.style.setProperty("--composer-clear", `${Math.ceil(el.getBoundingClientRect().height) + 8}px`);
    set();
    const ro = new ResizeObserver(set);
    ro.observe(el);
    return () => {
      ro.disconnect();
      root.style.removeProperty("--composer-clear");
    };
  }, [wrapRef, focused]);
  // Toolbar tiers by available width: labels → icons → extra options in a "+" menu.
  const roomy = width === 0 || width >= 700;
  const tight = width > 0 && width < 520;
  // The effort rides with the model: one chip, one menu (see pairModelEffort).
  const {
    options: configOptions,
    modelId,
    effort,
  } = useMemo(() => pairModelEffort(plainConfigOptions(agent)), [agent]);
  /** A Claude agent's Helpers menu folds like one more option, after the others. */
  const helpers = hasHelperChoice(agent);
  const ref = useRef<HTMLTextAreaElement>(null);
  const focusTick = useUi((s) => s.composerFocusTick);

  const working = agent.status === "working" || agent.status === "starting";
  const blocked = agent.status === "needs_permission";
  // A question waits above (typing here queues; it doesn't answer it).
  const asking = useApp((s) => blocked && latestPendingQuestion(s.items[agent.id]) !== null);
  // An approval waits too: its actions are docked above the composer (see ApprovalDock), so the
  // composer drops Stop / "Waiting…" while you answer.
  const approving = useApp((s) => blocked && latestPending(s.items[agent.id]) !== null);
  const docked = approving || asking;
  const resumable = agent.status === "interrupted" || agent.status === "stopped";
  const busy = working || blocked;
  // Sending while the agent works queues the message; it runs right after this turn.
  const busySend = useApp((s) => s.settings?.busySend ?? "deliver");
  const helperAllowed = canStartHelper(agent);
  const canSend =
    !resumable && (text.trim().length > 0 || attach.attachments.length > 0 || pastes.length > 0) && !sending;

  const query = slashQuery(text);
  const matches = useMemo(() => {
    if (query === null) return [];
    const seen = new Set(agent.availableCommands.map((c) => c.name.toLowerCase()));
    const combined = [
      ...BUILTIN_COMMANDS.filter((c) => !seen.has(c.name.toLowerCase())),
      ...agent.availableCommands,
    ];
    // Names first, then initials ("rc" finds remote-control), then anywhere in the name.
    return combined
      .map((c) => ({ c, rank: commandRank(c.name, query) }))
      .filter((m): m is { c: SlashCommand; rank: number } => m.rank !== null)
      .sort((a, b) => a.rank - b.rank)
      .map((m) => m.c);
  }, [agent.availableCommands, query]);
  const mention = slashQuery(text) === null ? mentionQuery(text, caret) : null;
  const debouncedMention = useDebounced(mention, 120);
  useEffect(() => {
    if (debouncedMention === null) {
      setFiles({ query: "", list: [] });
      return;
    }
    let cancelled = false;
    const q = debouncedMention;
    api
      .listFiles(agent.id, q)
      .then((f) => !cancelled && setFiles({ query: q, list: f }))
      .catch(() => !cancelled && setFiles({ query: q, list: [] }));
    return () => {
      cancelled = true;
    };
  }, [agent.id, debouncedMention]);

  const mode: "slash" | "mention" | null = slashDismissed
    ? null
    : matches.length > 0
      ? "slash"
      : mention !== null && files.query === mention && files.list.length > 0
        ? "mention"
        : null;
  const fileList = mode === "mention" ? files.list.slice(0, 50) : [];
  const suggestions: Suggestion[] =
    mode === "slash"
      ? matches.map((c) => ({
          key: c.name,
          label: (
            <>
              /{c.name}
              {c.hint && <span className="ml-1.5 text-steel">{c.hint}</span>}
            </>
          ),
          detail: c.description,
        }))
      : mode === "mention"
        ? fileList.map((f) => {
            const base = f.slice(f.lastIndexOf("/") + 1);
            const dir = f.slice(0, f.length - base.length);
            return {
              key: f,
              label: (
                <span className="flex items-center gap-2">
                  <FileText className="h-3.5 w-3.5 shrink-0 text-steel" />
                  {base}
                </span>
              ),
              detail: dir || null,
            };
          })
        : [];
  const slashOpen = suggestions.length > 0;
  // The list can shrink under a stale index (commands/files update); always clamp.
  const activeIndex = slashOpen ? Math.min(slashIndex, suggestions.length - 1) : 0;

  // Per-agent drafts (text and pictures) survive switching agents. Skipped on mount: the state starts from them.
  const draftFor = useRef(agent.id);
  const setAttachmentsRef = useRef(attach.setAttachments);
  setAttachmentsRef.current = attach.setAttachments;
  useEffect(() => {
    if (draftFor.current === agent.id) return;
    draftFor.current = agent.id;
    setText(getDraft(agent.id));
    setAttachmentsRef.current(getDraftAttachments(agent.id));
    setPastesRaw(getDraftPastes(agent.id));
    histIdx.current = null;
    setHint(null);
    setEscArmed(false);
  }, [agent.id]);
  useEffect(
    () => () => {
      if (escTimer.current) clearTimeout(escTimer.current);
    },
    [],
  );

  // Focus the composer on open, except while an approval is pending: then Y/A/N go to the
  // approval card (keyboard approvals), so keep focus off the textarea.
  const focusedForTick = useRef(focusTick);
  useEffect(() => {
    const explicit = focusTick !== focusedForTick.current;
    focusedForTick.current = focusTick;
    if (resumable || !focused) return;
    if (blocked && !explicit) return;
    ref.current?.focus();
  }, [agent.id, focusTick, resumable, focused]);

  // An approval arriving while the composer is focused with an empty draft releases focus.
  useEffect(() => {
    if (blocked && document.activeElement === ref.current && !ref.current?.value) ref.current?.blur();
  }, [blocked]);

  useEffect(() => setSlashIndex(0), [query, debouncedMention, mode]);

  // Auto-size. Browsers with `field-sizing: content` do it in CSS (no JS, no layout reads). Elsewhere:
  // appending only ever grows the box, so that case reads once and writes only if the text overflows;
  // anything else (a deletion, an edit in the middle) collapses and re-measures as before.
  const sized = useRef("");
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || FIELD_SIZING) return;
    const prev = sized.current;
    sized.current = text;
    const max = Math.round(window.innerHeight * 0.4);
    if (!el.style.height && text === "") return;
    if (el.style.height && text.length > prev.length && text.startsWith(prev)) {
      if (el.scrollHeight > el.clientHeight) el.style.height = `${Math.min(el.scrollHeight, max)}px`;
      return;
    }
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, max)}px`;
  }, [text]);

  const update = (v: string, nextCaret = v.length) => {
    histIdx.current = null;
    setText(v);
    textRef.current = v;
    setCaret(nextCaret);
    setDraft(agent.id, v);
    if (escArmed) setEscArmed(false);
    if (hint && v !== hint.prefix) setHint(null);
    if (slashQuery(v) === null && mentionQuery(v, nextCaret) === null) setSlashDismissed(false);
  };

  // A message for this agent that couldn't be sent comes back here, in front of what was typed since: also one
  // sent from a composer that was closed, or moved to another agent, before the send failed.
  const restoreUnsent = (u: Unsent) => {
    update(restoreDraft(textRef.current, u.text));
    if (u.pastes.length) setPastes([...u.pastes, ...pastesRef.current]);
    if (u.attachments.length) attach.merge(u.attachments);
  };
  const restoreUnsentRef = useRef(restoreUnsent);
  restoreUnsentRef.current = restoreUnsent;
  useEffect(() => onUnsentReturned(agent.id, (u) => restoreUnsentRef.current(u)), [agent.id]);

  // Text sent in from elsewhere (e.g. terminal output from the workspace panel).
  const updateRef = useRef(update);
  updateRef.current = update;
  useEffect(
    () =>
      onDraftInsert(agent.id, (insert) => {
        const cur = textRef.current;
        const next = cur.trim() ? `${cur.trimEnd()}\n\n${insert}` : insert;
        updateRef.current(next);
        requestAnimationFrame(() => {
          const el = ref.current;
          if (el) {
            el.focus();
            el.setSelectionRange(next.length, next.length);
          }
        });
      }),
    [agent.id],
  );

  // Images sent in from elsewhere (Preview screenshots and element crops). The same shot twice goes in once.
  const mergeRef = useRef(attach.merge);
  mergeRef.current = attach.merge;
  useEffect(
    () =>
      onAttachmentsInsert(agent.id, (incoming) => {
        const skipped = mergeRef.current(incoming);
        if (skipped.length) toast.info(skipped.join(". "));
      }),
    [agent.id],
  );

  const pickFile = (path: string) => {
    const before = text.slice(0, caret);
    const start = before.lastIndexOf("@");
    if (start < 0) return;
    const insert = `@${path} `;
    const next = `${text.slice(0, start)}${insert}${text.slice(caret)}`;
    const pos = start + insert.length;
    update(next, pos);
    requestAnimationFrame(() => {
      const el = ref.current;
      if (el) {
        el.focus();
        el.setSelectionRange(pos, pos);
      }
    });
  };

  const pick = (i: number) => {
    if (mode === "slash") {
      const c = matches[i];
      if (c) pickCommand(c);
    } else if (mode === "mention") {
      const f = fileList[i];
      if (f) pickFile(f);
    }
  };

  const pickCommand = (c: SlashCommand) => {
    const prefix = `/${c.name} `;
    update(prefix);
    setHint(c.hint ? { prefix, hint: c.hint } : null);
    requestAnimationFrame(() => {
      const el = ref.current;
      if (el) {
        el.focus();
        el.setSelectionRange(prefix.length, prefix.length);
      }
    });
  };

  /** Text taken back from the queue: replace an empty draft, otherwise append (never overwrite). */
  const takeBack = (body: string, images: Attachment[] = []) => {
    const cur = textRef.current;
    const next = cur.trim() ? `${cur.trimEnd()}\n\n${body}` : body;
    update(next);
    if (images.length) {
      const skipped = attach.merge(images);
      if (skipped.length) toast.info(skipped.join(". "));
    }
    if (resumable) {
      toast("Moved to your draft", { description: "Resume the agent to edit and send it." });
      return;
    }
    requestAnimationFrame(() => {
      const el = ref.current;
      if (el) {
        el.focus();
        el.setSelectionRange(next.length, next.length);
      }
    });
  };
  // A stable handle for the pinned dock (memoized), so it doesn't re-render with every keystroke here.
  const takeBackRef = useRef(takeBack);
  takeBackRef.current = takeBack;
  const stableTakeBack = useCallback((body: string, images?: Attachment[]) => takeBackRef.current(body, images), []);

  const insertTemplate = (body: string) => {
    const el = ref.current;
    if (!text.trim() || !el) {
      update(body);
    } else {
      const start = el.selectionStart ?? text.length;
      const end = el.selectionEnd ?? text.length;
      update(`${text.slice(0, start)}${body}${text.slice(end)}`);
    }
    requestAnimationFrame(() => ref.current?.focus());
  };

  /** Dictated text goes in at the caret; with "send after dictation" it is sent right away. */
  const insertDictation = (spoken: string, autoSend: boolean) => {
    const el = ref.current;
    const cur = textRef.current;
    const start = el ? Math.min(el.selectionStart ?? cur.length, cur.length) : cur.length;
    const end = el ? Math.min(el.selectionEnd ?? start, cur.length) : cur.length;
    const before = cur.slice(0, start);
    const lead = before && !/\s$/.test(before) ? " " : "";
    const inserted = `${lead}${spoken}`;
    const next = `${before}${inserted}${cur.slice(end)}`;
    update(next, start + inserted.length);
    if (autoSend) autoSendRef.current = next.trim();
    requestAnimationFrame(() => {
      const t = ref.current;
      if (!t) return;
      t.focus();
      t.setSelectionRange(start + inserted.length, start + inserted.length);
    });
  };
  const autoSendRef = useRef<string | null>(null);
  useEffect(() => {
    if (autoSendRef.current === null) return;
    const want = autoSendRef.current;
    autoSendRef.current = null;
    if (text.trim() !== want) return;
    if (canSend) void send();
    else toast.info("Dictation inserted, but the message can't be sent right now");
  });

  /**
   * Sends the message. `deliver`: while the agent works it goes into the running turn right away (it reads it
   * at its next step, nothing is stopped); otherwise it queues behind the turn (or just runs, when idle).
   * If sending fails the text comes back into the composer; the backend queues rather than drops a message
   * it couldn't deliver.
   */
  const submit = async (deliver: boolean) => {
    if (!canSend) return;
    const typed = expandCommandShortcut(text.trim(), agent.availableCommands);
    const value = withPastes(typed, pastes);
    const images = attach.attachments;
    const held = pastes;
    setSending(true);
    update("");
    attach.clear();
    setPastes([]);
    setHint(null);
    // Only a message that starts a turn is held near the top as its reply comes in (see anchor.ts). One sent
    // while the agent is starting may (a warm-up has no turn yet); the conversation tells which.
    const startsTurn = !busy || agent.status === "starting";
    announcePromptSent(agent.id, startsTurn);
    try {
      await api.sendPrompt(agent.id, value, images, deliver);
    } catch (e) {
      announcePromptSent(agent.id, startsTurn, true);
      returnUnsent(agent.id, { text: typed, pastes: held, attachments: images });
      toast.error("Couldn't send prompt", { description: errorMessage(e) });
    } finally {
      setSending(false);
    }
  };

  /** Run the message in a new helper agent, in parallel with this one. */
  const startHelper = async () => {
    if (!canSend || !helperAllowed) return;
    const typed = expandCommandShortcut(text.trim(), agent.availableCommands);
    const value = withPastes(typed, pastes);
    const images = attach.attachments;
    const held = pastes;
    setSending(true);
    update("");
    attach.clear();
    setPastes([]);
    setHint(null);
    try {
      const helper = await api.spawnHelper(agent.id, value, images);
      useApp.getState().upsertAgent(helper);
      toast(`Started helper · ${helper.title}`, {
        action: { label: "Open", onClick: () => useUi.getState().openAgent(helper.id) },
      });
    } catch (e) {
      returnUnsent(agent.id, { text: typed, pastes: held, attachments: images });
      toast.error("Couldn't start a helper", { description: errorMessage(e) });
    } finally {
      setSending(false);
    }
  };

  /** The agent takes a message into its running turn now (not for commands, or while the queue is on hold). */
  const canDeliver = busy && !!agent.steerable && !agent.queuePaused && !isSlashCommand(text);

  /** What the main button does (and says) while busy. */
  const primary = decideBusySend(busySend, "queueButton", helperAllowed, canDeliver);
  // The toolbar measures itself: session options that don't fit move into the ⚙ menu, then Stop / Send lose their
  // labels, then the working dot goes, so the row never spills out of the box (what it needs depends on the agent's
  // options and its state).
  const toolbarRef = useRef<HTMLDivElement>(null);
  const actionsRef = useRef<HTMLDivElement>(null);
  const fold = useToolbarFit(
    toolbarRef,
    actionsRef,
    [
      configOptions.map((o) => `${o.id}=${o.currentValue}`).join(","),
      effort && `effort=${effort.currentValue}`,
      helpers && `helpers=${agent.subagentModel ?? ""}/${agent.subagentEffort ?? ""}`,
      busy,
      docked,
      resumable,
      primary,
      roomy,
      roomForHints,
      attach.attachments.length,
    ].join("|"),
    configOptions.length + (helpers ? 1 : 0),
    tight,
  );
  const helpersInline = helpers && fold.inline > configOptions.length;
  const inlineOptions = configOptions.slice(0, fold.inline);
  // Minimal: how it may act stays on the left; model, effort and the rest sit by the send button.
  const leftOptions = minimal ? inlineOptions.filter((o) => o.category === "mode") : inlineOptions;
  const rightOptions = minimal ? inlineOptions.filter((o) => o.category !== "mode") : [];
  /** Minimal, while working with nothing typed: the round accent button stops the turn. */
  const stopIsMain = minimal && !canSend && !blocked;
  /** Whether the split-button dropdown has at least one alternative action to offer. */
  const hasBusyAlternatives = primary !== "queue" || canDeliver || helperAllowed;

  /** Non-interrupting read-only side question (`/btw <question>`). Never stops or queues behind the main turn. */
  const askSide = async (question: string) => {
    const raw = text.trim();
    if (!question) {
      toast.info("Type a question after /btw");
      return;
    }
    setSending(true);
    update("");
    setHint(null);
    try {
      const entry = await api.askSideQuestion(agent.id, question);
      useSideChat.getState().upsert(entry);
    } catch (e) {
      returnUnsent(agent.id, { text: raw, pastes: [], attachments: [] });
      toast.error("Couldn't run side question", { description: errorMessage(e) });
    } finally {
      setSending(false);
    }
  };

  /** One send gesture. While busy: into the running turn, queued, or a helper, per setting and gesture. */
  const send = async (intent: BusyIntent = "enter") => {
    if (!canSend) return;
    const btw = parseBtwCommand(text);
    if (btw) return void askSide(btw.question);
    if (busy) {
      const d = decideBusySend(busySend, intent, helperAllowed, canDeliver);
      if (d === "helper") return void startHelper();
      return void submit(d === "deliver");
    }
    await submit(false);
  };

  /** Up arrow on an empty composer: the newest queued message comes back for editing. */
  const recallQueued = async () => {
    const r = recall.current!;
    // A press while the last one is still out waits for it, instead of asking for the same message twice.
    const last = r.next(agent.queue);
    if (!last) return;
    try {
      const removed = await r.take(last, () => api.removeQueued(agent.id, last.id));
      if (removed === null) toast("That message already ran", { description: "It's in the conversation now." });
      else takeBack(removed.text, removed.attachments);
    } catch (e) {
      toast.error("Couldn't take the queued message back", { description: errorMessage(e) });
    }
  };

  /** Esc on an empty draft stops the turn, but only on a second press (never by accident). */
  const onEscape = () => {
    if (escArmed) {
      if (escTimer.current) clearTimeout(escTimer.current);
      setEscArmed(false);
      void cancelTurn(agent);
      return;
    }
    setEscArmed(true);
    if (escTimer.current) clearTimeout(escTimer.current);
    escTimer.current = setTimeout(() => setEscArmed(false), ESC_ARM_MS);
  };

  /** Shows entry `i` of what you sent (or the empty box again when `i` is null), caret at the end. */
  const showHistory = (list: string[], i: number | null) => {
    const v = i === null ? "" : list[i];
    update(v);
    histIdx.current = i;
    requestAnimationFrame(() => ref.current?.setSelectionRange(v.length, v.length));
  };

  /** Up/Down like a shell, but only from an empty box or with the caret on the first/last line. */
  const browseHistory = (e: React.KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (e.shiftKey || e.metaKey || e.ctrlKey || e.altKey) return false;
    const up = e.key === "ArrowUp";
    const el = e.currentTarget;
    const list = sentHistory(useApp.getState().items[agent.id]);
    // The history can shrink while browsing (older items unloaded): start over then.
    if (histIdx.current !== null && histIdx.current >= list.length) histIdx.current = null;
    const at = histIdx.current;
    if (at === null && !(up && text === "" && attach.attachments.length === 0 && pastes.length === 0)) return false;
    if (list.length === 0) return false;
    const s = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? s;
    if (at === null) {
      e.preventDefault();
      showHistory(list, list.length - 1);
      return true;
    }
    if (up ? !caretOnFirstLine(text, s, end) : !caretOnLastLine(text, s, end)) return false;
    e.preventDefault();
    if (up) showHistory(list, Math.max(0, at - 1));
    else showHistory(list, at + 1 < list.length ? at + 1 : null);
    return true;
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (composing(e)) return;
    if (slashOpen) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const d = e.key === "ArrowDown" ? 1 : -1;
        setSlashIndex((activeIndex + d + suggestions.length) % suggestions.length);
        return;
      }
      // Enter on a command typed out in full sends it; completing it first would need a second Enter.
      const typed = mode === "slash" ? matches[activeIndex] : undefined;
      // (A command that needs something after it, like "<pr-number>", is completed instead.)
      const whole =
        e.key === "Enter" && typed !== undefined && typed.name === query && !typed.hint?.trim().startsWith("<");
      if ((e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) && !whole) {
        e.preventDefault();
        pick(activeIndex);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setSlashDismissed(true);
        return;
      }
    }
    if (
      e.key === "ArrowUp" &&
      !e.shiftKey &&
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      text === "" &&
      attach.attachments.length === 0 &&
      agent.queue.length > 0
    ) {
      // Like Claude Code: Up on an empty prompt takes your newest queued message back to edit it. (A held key
      // repeats before the first answer is back: the same message would be taken twice, and "already ran" shown.)
      e.preventDefault();
      if (!e.repeat) void recallQueued();
    } else if ((e.key === "ArrowUp" || e.key === "ArrowDown") && !slashOpen && browseHistory(e)) {
      // handled
    } else if (e.key === "Escape" && histIdx.current !== null) {
      e.preventDefault();
      showHistory([], null);
    } else if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send(e.metaKey || e.ctrlKey ? "modEnter" : "enter");
    } else if (e.key === "Escape" && busy && text.trim() === "" && attach.attachments.length === 0) {
      e.preventDefault();
      onEscape();
    }
  };

  const name = useIdentity(agent.provider, agent.customAgentId).short;
  const justDone = useIsDone(agent);
  const bg = useBackground(agent.id);
  const bgNote = backgroundNote(bg);
  const placeholder = blocked
    ? asking
      ? primary === "deliver"
        ? `Answer above, or type a message…`
        : `Answer above, or queue a message…`
      : primary === "deliver"
        ? `Approve or deny above, or type a message…`
        : `Approve or deny above, or queue a message for after this turn…`
    : working
      ? agent.queue.length > 0
        ? `${name} is working. ${primary === "deliver" ? "Type another message" : "Queue another message"}…  ↑ edits the last queued one`
        : primary === "deliver"
          ? `${name} is working. Type a follow-up: it reads it at its next step…`
          : `${name} is working. Queue a follow-up message…`
      : bgNote
        ? `Turn finished. ${bgNote}. Reply, or start something new…`
        : justDone
          ? `Done. Reply, or start something new…`
          : agent.availableCommands.length > 0
            ? `Message ${name}…  / for commands, @ for files`
            : `Message ${name}…  @ to mention files`;

  // The message text and the hint laid over it share one box. Minimal's single pane reads a size larger.
  const textBox = cn(
    "px-4 pb-1 pt-3.5 text-[13.5px] leading-[22px]",
    minimal && !compact && !tight && "px-[18px] pt-4 text-[15px] leading-6",
  );
  // Icons only: the session options are what you read here; these explain themselves on hover.
  const tools = (
    <>
      <AttachButton
        onClick={attach.openPicker}
        count={attach.attachments.length}
        iconOnly
        className="minimal:h-7 minimal:min-w-7 minimal:justify-center minimal:rounded-lg"
      />
      <TemplatePicker
        onInsert={insertTemplate}
        trigger={
          <button
            type="button"
            aria-label="Prompt templates"
            className="inline-flex h-6 w-6 items-center justify-center rounded-md text-muted transition-colors hover:bg-raised hover:text-fg data-[state=open]:bg-raised data-[state=open]:text-fg minimal:h-7 minimal:w-7 minimal:rounded-lg"
          >
            <BookText className="h-3.5 w-3.5" />
          </button>
        }
      />
    </>
  );

  return (
    // In a short pane (a grid tile) the docks above the message box give way and scroll, so the box and
    // every dock action stay inside the pane instead of spilling past its bottom.
    <div
      ref={wrapRef}
      data-dictation-scope
      className={cn("flex min-h-0 flex-col pb-4 pt-1", tight ? "px-3" : "px-6")}
    >
      <div
        className={cn("mx-auto flex min-h-0 w-full flex-col", width >= 1330 ? "max-w-[1000px]" : "max-w-[860px]")}
      >
        <div className="min-h-0 overflow-y-auto overscroll-contain">
          <SideChatDock agentId={agent.id} />
          <PinnedDock
            agent={agent}
            focused={focused}
            compact={compact || tight}
            resumable={resumable}
            onEditQueued={stableTakeBack}
          />
        </div>
        {resumable ? (
          <ResumeBanner agent={agent} />
        ) : (
          <div
            {...attach.dropHandlers}
            className={
              minimal
                ? "m-composer group relative"
                : cn(
                    "group relative rounded-2xl border bg-card shadow-[0_10px_40px_-16px_rgba(0,0,0,0.7)] transition-[border-color,box-shadow] duration-150 edge-strong",
                    "border-line-strong focus-within:border-accent/50 focus-within:shadow-[0_0_0_3px_color-mix(in_srgb,var(--accent)_12%,transparent),0_10px_40px_-16px_rgba(0,0,0,0.7)]",
                  )
            }
          >
            {attach.dragging && <DropOverlay />}
            {escArmed && (
              <div
                role="status"
                className="flex items-center gap-2 rounded-t-2xl border-b border-warn/25 minimal:rounded-t-[17px] bg-warn/[0.08] px-4 py-1.5 text-caption font-medium text-warn"
              >
                <Kbd>Esc</Kbd>
                {blocked
                  ? "Respond to the request above, or press Esc again to stop the turn"
                  : "Press Esc again to stop the turn"}
              </div>
            )}
            <input {...attach.inputProps} />
            {slashOpen && mode && (
              <SuggestMenu
                title={mode === "slash" ? `${name} commands` : "Files"}
                items={suggestions}
                active={activeIndex}
                onHover={setSlashIndex}
                onPick={pick}
                mono={mode === "slash"}
              />
            )}
            <AttachmentStrip
              attachments={attach.attachments}
              onRemove={attach.remove}
              className="px-4 pt-3"
              size={52}
            />
            {pastes.length > 0 && (
              <ul className="flex flex-wrap gap-2 px-4 pt-3" aria-label="Pasted text">
                {pastes.map((p, i) => (
                  <li
                    key={p.id}
                    className="flex h-7 items-center gap-1.5 rounded-lg border border-line-strong bg-base pl-2 pr-1 text-small"
                  >
                    <FileText className="h-3.5 w-3.5 shrink-0 text-steel" />
                    <span className="text-fg">{pastes.length > 1 ? `Pasted text ${i + 1}` : "Pasted text"}</span>
                    <span className="text-steel">
                      {sizeLabel(p.text.length)}, {lineCount(p.text).toLocaleString()} lines
                    </span>
                    <button
                      type="button"
                      className="rounded-md px-1.5 text-steel hover:bg-raised hover:text-fg"
                      onClick={() => {
                        setPastes(pastes.filter((q) => q.id !== p.id));
                        const cur = textRef.current;
                        const el = ref.current;
                        const at = el ? Math.min(el.selectionStart ?? cur.length, cur.length) : cur.length;
                        update(`${cur.slice(0, at)}${p.text}${cur.slice(at)}`, at + p.text.length);
                        el?.focus();
                      }}
                    >
                      Paste as text instead
                    </button>
                    <button
                      type="button"
                      aria-label="Remove pasted text"
                      className="flex h-5 w-5 items-center justify-center rounded-md text-muted hover:bg-err hover:text-err-fg"
                      onClick={() => setPastes(pastes.filter((q) => q.id !== p.id))}
                    >
                      <X className="h-3 w-3" strokeWidth={2.5} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {working && (
              <div className="shimmer-bar absolute inset-x-4 top-0 h-px overflow-hidden rounded-full" aria-hidden />
            )}
            <div className="relative">
              {hint && text === hint.prefix && (
                <div aria-hidden className={cn("pointer-events-none absolute inset-0 whitespace-pre-wrap", textBox)}>
                  <span className="invisible">{text}</span>
                  <span className="text-steel">{hint.hint}</span>
                </div>
              )}
              <textarea
                ref={ref}
                value={text}
                rows={1}
                aria-label={`Message ${name}`}
                dir="auto"
                aria-autocomplete="list"
                aria-controls={slashOpen ? "slash-menu" : undefined}
                aria-activedescendant={slashOpen ? `suggest-${activeIndex}` : undefined}
                placeholder={placeholder}
                onChange={(e) => update(e.target.value, e.target.selectionStart ?? e.target.value.length)}
                onSelect={(e) => setCaret(e.currentTarget.selectionStart ?? 0)}
                onPaste={(e) => {
                  const big = e.clipboardData.getData("text/plain");
                  if (isBigPaste(big)) {
                    e.preventDefault();
                    // A paste replaces the selection; the chip takes the text, so the selection just goes.
                    const el = e.currentTarget;
                    const a = el.selectionStart ?? 0;
                    const b = el.selectionEnd ?? a;
                    if (b > a) update(text.slice(0, a) + text.slice(b), a);
                    setPastes([...pastesRef.current, { id: nextPasteId(), text: big }]);
                    return;
                  }
                  attach.onPaste(e);
                }}
                onKeyDown={onKeyDown}
                onBlur={() => setSlashDismissed(true)}
                onFocus={() => {
                  setSlashDismissed(false);
                  // Tabbing into another tile's composer makes that tile the focused one (a click already does).
                  if (compact && !focused) useUi.getState().openAgent(agent.id);
                }}
                className={cn(
                  "relative block max-h-[40vh] min-h-[52px] w-full resize-none field-sizing-content bg-transparent text-fg placeholder:text-steel focus:outline-hidden",
                  textBox,
                )}
              />
            </div>
            <div ref={toolbarRef} className="flex items-center gap-2 px-2.5 pb-2.5 pt-1 minimal:pt-1.5">
              <div className="flex min-w-0 shrink-0 items-center gap-0.5">
                {minimal && tools}
                {leftOptions.map((opt) => (
                  <ConfigSelect
                    key={opt.id}
                    agent={agent}
                    option={opt}
                    effort={opt.id === modelId ? effort : null}
                    compact={!roomy}
                  />
                ))}
                {helpersInline && !minimal && <HelperSelect agent={agent} compact={!roomy} />}
                <ConfigOverflowMenu
                  agent={agent}
                  options={configOptions.slice(fold.inline)}
                  modelId={modelId}
                  effort={effort}
                  extra={helpers && !helpersInline ? <HelperSubmenu agent={agent} /> : undefined}
                />
                {!minimal && tools}
                <span className={cn("mx-1.5 h-4 w-px bg-line", (!busy || fold.bare) && "hidden")} aria-hidden />
              </div>
              {/* Never narrower than the dot: a squeeze shows up as overflow and folds the toolbar instead of halving it. */}
              <div
                className={cn(
                  "flex items-center gap-1.5 overflow-hidden text-meta text-steel",
                  // A container, so the status label and the key hint show whole or not at all.
                  busy ? "@container min-w-2 flex-1" : "@container min-w-0 flex-1",
                  fold.bare && "hidden",
                )}
              >
                {busy ? (
                  <>
                    {/* A still dot; its label shows whenever it fits (a lone dot reads as noise). */}
                    <span
                      className={cn(
                        "h-2 w-2 shrink-0 rounded-full",
                        blocked ? "bg-warn" : "bg-accent",
                      )}
                    />
                    <span className="sr-only whitespace-nowrap @[6.5rem]:not-sr-only">
                      {blocked ? "Waiting for you" : "Working…"}
                    </span>
                  </>
                ) : (
                  <span className={cn("hidden items-center gap-1", keyHints && "@[12rem]:flex")}>
                    <span className="mr-2 h-4 w-px bg-line" aria-hidden />
                    <Kbd>⏎</Kbd> send <span className="mx-1 text-line-strong">·</span> <Kbd>⇧</Kbd>
                    <Kbd>⏎</Kbd> newline
                  </span>
                )}
              </div>
              <div ref={actionsRef} className="ml-auto flex shrink-0 items-center gap-1.5">
                {rightOptions.length + (helpersInline && minimal ? 1 : 0) > 0 && (
                  <div className="flex shrink-0 items-center gap-0.5">
                    {rightOptions.map((opt) => (
                      <ConfigSelect
                        key={opt.id}
                        agent={agent}
                        option={opt}
                        effort={opt.id === modelId ? effort : null}
                        compact={!roomy}
                      />
                    ))}
                    {helpersInline && <HelperSelect agent={agent} compact={!roomy} />}
                  </div>
                )}
                <ComposerVoiceButtons onText={insertDictation} />
                {busy && !docked && (
                  <Tooltip content="Stop this turn" shortcut={["Esc ×2"]}>
                    <Button
                      size="sm"
                      variant={blocked ? "ghost" : "secondary"}
                      onClick={() => void cancelTurn(agent)}
                      aria-label="Stop this turn"
                      className={cn("gap-1.5", minimal && (stopIsMain ? "m-send" : "m-round"))}
                    >
                      <Square className="!h-3 !w-3 fill-current" />
                      {!fold.iconButtons && !minimal && "Stop"}
                    </Button>
                  </Tooltip>
                )}
                {/* Minimal: nothing to send yet, so the split button waits (its menu would only say "type first"). */}
                {(busy && docked && !canSend) || (busy && minimal && !canSend) ? null : busy ? (
                  <div className={cn("flex items-center", minimal && "m-send-split")}>
                    <Tooltip
                      content={
                        primary === "deliver"
                          ? `Send now: ${name} reads it at its next step and keeps working. Nothing is stopped${helperAllowed ? ` · ${modKey}⏎ starts a helper instead` : ""}`
                          : primary === "helper"
                            ? "Start a helper: works in parallel and merges back"
                            : `Queue message: runs right after the current turn${helperAllowed ? ` · ${modKey}⏎ starts a helper instead` : ""}`
                      }
                      shortcut={["⏎"]}
                    >
                      <Button
                        size={fold.iconButtons ? "icon-sm" : "sm"}
                        // Flat until there's something to send, so it doesn't read as clickable.
                        variant={canSend ? "primary" : "secondary"}
                        disabled={!canSend}
                        onClick={() => void send("queueButton")}
                        aria-label={
                          primary === "deliver"
                            ? "Send into the running turn"
                            : primary === "helper"
                              ? "Start a helper with this message"
                              : "Queue message (runs after the current turn)"
                        }
                        className="rounded-l-lg rounded-r-none minimal:rounded-l-full"
                      >
                        {primary === "deliver" ? (
                          <ArrowUp className="!h-4 !w-4" strokeWidth={2.5} />
                        ) : primary === "helper" ? (
                          <GitFork className="!h-4 !w-4" />
                        ) : (
                          <ListPlus className="!h-4 !w-4" />
                        )}
                        {!fold.iconButtons &&
                          (primary === "deliver" ? "Send" : primary === "helper" ? "Helper" : "Queue")}
                      </Button>
                    </Tooltip>
                    {hasBusyAlternatives && (
                      <DropdownMenu>
                        <Tooltip content="More ways to send" side="top">
                          <DropdownMenuTrigger asChild>
                            <Button
                              size="icon-sm"
                              variant={canSend ? "primary" : "secondary"}
                              aria-label="More ways to send"
                              className="w-6 rounded-l-none rounded-r-lg border-l border-l-black/20 minimal:w-7 minimal:rounded-r-full"
                            >
                              <ChevronDown className="!h-3.5 !w-3.5" />
                            </Button>
                          </DropdownMenuTrigger>
                        </Tooltip>
                        <DropdownMenuContent align="end" side="top">
                          {primary !== "deliver" && canDeliver && (
                            <DropdownMenuItem disabled={!canSend} onSelect={() => void send("deliverMenu")}>
                              <ArrowUp /> Send into the running turn
                              <span className="ml-auto pl-4 text-micro text-steel">read at its next step</span>
                            </DropdownMenuItem>
                          )}
                          {primary !== "queue" && (
                            <DropdownMenuItem disabled={!canSend} onSelect={() => void send("queueMenu")}>
                              <ListPlus /> Queue until the turn ends
                              <span className="ml-auto pl-4 text-micro text-steel">nothing interrupted</span>
                            </DropdownMenuItem>
                          )}
                          {primary !== "helper" && helperAllowed && (
                            <DropdownMenuItem disabled={!canSend} onSelect={() => void send("helperMenu")}>
                              <GitFork /> Start a helper now
                              <span className="ml-auto pl-4 text-micro text-steel">{modKey}⏎</span>
                            </DropdownMenuItem>
                          )}
                          {!canSend && (
                            <div className="px-2.5 pb-1.5 pt-0.5 text-meta text-steel">Type a message first.</div>
                          )}
                        </DropdownMenuContent>
                      </DropdownMenu>
                    )}
                  </div>
                ) : (
                  <Tooltip
                    content={agent.queuePaused && agent.queue.length > 0 ? "Send (resumes the paused queue)" : "Send"}
                    shortcut={["⏎"]}
                  >
                    <Button
                      size="icon-sm"
                      variant={canSend ? "primary" : "secondary"}
                      disabled={!canSend}
                      onClick={() => void send()}
                      aria-label={agent.queuePaused && agent.queue.length > 0 ? "Send and resume queue" : "Send"}
                      className={cn("rounded-lg", minimal && "m-send")}
                    >
                      <ArrowUp className="!h-4 !w-4" strokeWidth={2.5} />
                    </Button>
                  </Tooltip>
                )}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function SuggestMenu({
  title,
  items,
  active,
  onHover,
  onPick,
  mono,
}: {
  title: string;
  items: Suggestion[];
  active: number;
  onHover: (i: number) => void;
  onPick: (i: number) => void;
  mono: boolean;
}) {
  const listRef = useRef<HTMLUListElement>(null);
  useEffect(() => {
    const box = listRef.current;
    const el = box?.children[active] as HTMLElement | undefined;
    if (!el || !box) return;
    if (el.offsetTop < box.scrollTop) box.scrollTop = el.offsetTop;
    else if (el.offsetTop + el.offsetHeight > box.scrollTop + box.clientHeight)
      box.scrollTop = el.offsetTop + el.offsetHeight - box.clientHeight;
  }, [active]);

  return (
    <div
      className="anim-pop absolute inset-x-0 bottom-full z-20 mb-2 overflow-hidden rounded-xl border border-line-strong bg-raised/95 shadow-[0_16px_48px_-8px_rgba(0,0,0,0.55)] backdrop-blur-xl edge"
      data-state="open"
    >
      <div className="flex items-center justify-between border-b border-line px-3 py-1.5 eyebrow text-steel">
        <span>{title}</span>
        <span className="flex items-center gap-1 font-normal normal-case tracking-normal">
          <Kbd>↑</Kbd>
          <Kbd>↓</Kbd>
          <Kbd>Tab</Kbd> to complete
        </span>
      </div>
      <ul ref={listRef} id="slash-menu" role="listbox" aria-label={title} className="max-h-[240px] overflow-y-auto p-1">
        {items.map((it, i) => (
          <li
            key={it.key}
            id={`suggest-${i}`}
            role="option"
            aria-selected={i === active}
            onMouseEnter={() => onHover(i)}
            // Keep focus in the textarea.
            onMouseDown={(e) => {
              e.preventDefault();
              onPick(i);
            }}
            className={cn(
              "flex cursor-default items-center gap-3 rounded-lg px-2.5 py-1.5",
              i === active && "bg-gunmetal/80",
            )}
          >
            <span className={cn("shrink-0 text-small text-fg", mono ? "font-mono" : "")}>{it.label}</span>
            {it.detail && (
              <span
                className={cn("min-w-0 truncate text-caption text-muted", !mono && "font-mono text-micro text-steel")}
              >
                {it.detail}
              </span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function ResumeBanner({ agent }: { agent: Agent }) {
  const interrupted = agent.status === "interrupted";
  const [busy, setBusy] = useState(false);
  return (
    <div
      className={cn(
        "mb-2.5 flex items-center gap-3 rounded-xl border px-3.5 py-2.5 minimal:rounded-[18px]",
        interrupted ? "border-violet/35 bg-violet/[0.08]" : "border-line-strong bg-card/70",
      )}
    >
      <span
        className={cn(
          "flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border",
          interrupted ? "border-violet/40 bg-violet/15 text-violet" : "border-line-strong bg-raised text-steel",
        )}
      >
        <RotateCcw className="h-3.5 w-3.5" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium">{interrupted ? "Interrupted mid-turn" : "Agent shut down"}</div>
        <div className="truncate text-caption text-muted">
          {interrupted
            ? "The session is saved. Resume continues the turn from exactly where it stopped."
            : "The session is saved. Resume to reattach and keep chatting."}
        </div>
      </div>
      <Button
        size="sm"
        variant={interrupted ? "primary" : "secondary"}
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          await resumeAgent(agent);
          setBusy(false);
        }}
      >
        <Play className="!h-3.5 !w-3.5" />
        Resume
      </Button>
    </div>
  );
}

export const Composer = memo(ComposerImpl);
