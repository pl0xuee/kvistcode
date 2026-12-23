import {
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { expandCommandShortcut } from "@shared/slashCommands";
import {
  composerPlaceholders,
  filterCommands,
  insertCommand,
  pickPlaceholder,
  queueSending,
  reconcilePending,
  SEND_HOLD_MS,
  showResumeQueue,
  slashQuery,
  STOP_ARM_MS,
  stopTap,
  submitButton,
} from "@/lib/composerLogic";
import { insertAtCaret } from "@/lib/templates";
import { MAX_ATTACHMENTS, mergeAttachments } from "@/lib/attachments";
import { cancelTurn, clearQueue, pushToast, removeQueued, resumeQueue, sendPrompt, sendQueuedNow, toastError } from "@/lib/controller";
import { confirmAction } from "@/lib/confirm";
import { cn } from "@/lib/cn";
import { agentIdentity, isBusy } from "@/lib/meta";
import { busySendPlan, type BusySend } from "@/lib/sendOptions";
import { draftGeneration, draftKey, joinDraft, onDraftAppend, onDraftsPurged, saveDraft, takeUnsent } from "@/lib/drafts";
import { backgroundActive, tasksRunning, tasksSentence, withSubagents } from "@/lib/background";
import { useAgentAsking, useBackground } from "@/lib/selectors";
import { useBackgroundSubagentCount } from "@/lib/subagents";
import { storage } from "@/lib/storage";
import { getState, useStore, type PendingPrompt } from "@/lib/store";
import type { Agent, Attachment, QueuedPrompt } from "@/lib/types";
import { AttachButton, AttachmentTray, usePhotoPicker } from "./Attachments";
import { Icon, Spinner } from "./Icon";
import { TemplateSheet } from "./TemplateSheet";

const MAX_HEIGHT = 168;
const NO_QUEUE: QueuedPrompt[] = [];
const NO_PENDING: PendingPrompt[] = [];

/**
 * Messages that failed, or were still going out, before a reload come back into the box, ahead of what was
 * typed. Not those that did get through (only their reply was lost): they are in the conversation or the queue.
 */
function withUnsent(agentId: string, typed: string) {
  const s = getState();
  const shown = new Set((s.pendingPrompts[agentId] ?? []).map((p) => p.key));
  const back = takeUnsent(agentId, shown).map((u) => ({ text: u.text, afterSeq: u.afterSeq ?? Infinity, sent: true, failed: false }));
  const lost = reconcilePending(back, s.timelines[agentId]?.items ?? [], s.agents[agentId]?.queue);
  if (!lost.length) return typed;
  const text = [...lost.map((u) => u.text), typed].filter((t) => t.trim()).join("\n\n");
  storage.set(draftKey(agentId), text);
  return text;
}

const savedDraft = (agentId: string) => storage.get(draftKey(agentId)) ?? "";

export const loadDraft = (agentId: string) => withUnsent(agentId, savedDraft(agentId));

/** One tap removes a queued message, so the tap can be taken back. */
async function removeWithUndo(agentId: string, qid: string) {
  const removed = await removeQueued(agentId, qid);
  if (!removed) return;
  pushToast({
    tone: "info",
    title: "Queued message removed",
    body: null,
    agentId: null,
    reason: null,
    duration: 6_000,
    action: { label: "Undo", run: () => void sendPrompt(agentId, removed.text, removed.attachments, undefined, "queue") },
  });
}

/** Photos picked but not sent, per agent (memory only: they can be megabytes). */
const draftPhotos = new Map<string, Attachment[]>();
onDraftsPurged((agentId) => (agentId === null ? draftPhotos.clear() : draftPhotos.delete(agentId)));

/**
 * Sticky prompt box. Messages can be sent while the agent works (they queue
 * behind the current turn). Enter inserts a newline on touch keyboards and
 * sends with a hardware keyboard (Shift+Enter for a newline); Ctrl/⌘+Enter
 * always sends. Typing "/" offers the agent's slash commands. Text drafts
 * survive reloads per agent.
 */
export interface ComposerHandle {
  /** Put a message back into the box (editing a failed one): in front of what is typed, with its photos. */
  setText: (text: string, photos?: Attachment[]) => void;
}

/**
 * The draft lives here (not in the agent screen) so typing only re-renders
 * the composer, never the timeline above it.
 */
export const Composer = memo(function Composer({
  agent,
  banner,
  handle,
  tools,
  onSend,
}: {
  agent: Agent;
  banner?: ReactNode;
  handle?: RefObject<ComposerHandle | null>;
  /** A message was sent from the box (the screen shows the end of the conversation, where it lands). */
  onSend?: () => void;
  /** The desktop layout (headless server, wide window): the box takes the desktop's shape, with these in its bottom row. */
  tools?: ReactNode;
}) {
  const ref = useRef<HTMLTextAreaElement>(null);
  // Until the conversation is in, there is no telling which unsent messages got through (see `withUnsent`).
  const loaded = useStore((s) => s.timelines[agent.id]?.status === "ready");
  const [value, onChange] = useState(() => (loaded ? loadDraft : savedDraft)(agent.id));
  const [attachments, setAttachments] = useState<Attachment[]>(() => draftPhotos.get(agent.id) ?? []);
  useImperativeHandle(
    handle,
    () => ({
      setText: (text: string, photos: Attachment[] = []) => {
        if (text) onChange((v) => (v.trim() ? `${text}\n\n${v}` : text));
        if (photos.length) setAttachments((cur) => mergeAttachments(cur, photos).list);
        ref.current?.focus({ preventScroll: true });
      },
    }),
    [],
  );
  const picker = usePhotoPicker(attachments, (list) => setAttachments((cur) => mergeAttachments(cur, list).list));
  const customAgents = useStore((s) => s.customAgents);
  const templates = useStore((s) => s.templates);
  const [templatesOpen, setTemplatesOpen] = useState(false);
  const caret = useRef<{ start: number; end: number } | null>(null);
  const cancelling = useStore((s) => !!s.busy[`cancel:${agent.id}`]);
  const busy = isBusy(agent.status);
  const name = agentIdentity(agent, customAgents).short;
  const canSend = value.trim().length > 0 || attachments.length > 0;
  // When the last message went: Send stays under the finger for a moment after it (see `submitButton`).
  const [sentAt, setSentAt] = useState<number | null>(null);
  useEffect(() => {
    if (sentAt === null) return;
    const t = setTimeout(() => setSentAt(null), SEND_HOLD_MS);
    return () => clearTimeout(t);
  }, [sentAt]);
  const showStop = submitButton(busy, canSend, sentAt, Date.now()) === "stop";
  // While the agent works: where this message goes (into the running turn, or behind it).
  const [chosen, setChosen] = useState<BusySend | null>(null);
  const plan = busySendPlan(agent, value, busy, chosen);
  useEffect(() => {
    if (!canSend || !busy) setChosen(null);
  }, [canSend, busy]);

  const query = slashQuery(value);
  const commands = useMemo(
    () => (query === null ? [] : filterCommands(agent.availableCommands ?? [], query)),
    [agent.availableCommands, query],
  );

  // The longest placeholder that fits on one line (a wrapped one would make the empty box taller).
  const asking = useAgentAsking(agent.id);
  const bg = withSubagents(useBackground(agent), useBackgroundSubagentCount(agent.id));
  const bgKind = !backgroundActive(bg) ? null : bg.workflows > 0 ? "workflow" : tasksRunning(bg) > 0 ? tasksSentence(bg) : "agents";
  const candidates = useMemo(() => composerPlaceholders(agent, name, asking, bgKind), [agent.status, agent.unread, agent.availableCommands, agent.steerable, name, asking, bgKind]);
  const [placeholder, setPlaceholder] = useState(() => candidates[candidates.length - 1]);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pick = () => {
      const ctx = document.createElement("canvas").getContext("2d");
      if (!ctx || el.clientWidth <= 0) return setPlaceholder(candidates[candidates.length - 1]);
      const cs = getComputedStyle(el);
      ctx.font = cs.font;
      // The text area is the box minus its horizontal padding: measuring against the whole box let a
      // placeholder that didn't fit through, and it was cut off.
      const room = el.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0) - 2;
      // 8% slack: canvas metrics run a little narrower than the text area's own layout.
      setPlaceholder(pickPlaceholder(candidates, (t) => ctx.measureText(t).width * 1.08 <= room));
    };
    pick();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(pick);
    ro.observe(el);
    return () => ro.disconnect();
  }, [candidates]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_HEIGHT)}px`;
    el.style.overflowY = el.scrollHeight > MAX_HEIGHT ? "auto" : "hidden";
  }, [value]);

  // Drafts persist (debounced while typing, and immediately when leaving the
  // screen, e.g. with Android Back) so they're never lost. Text typed before a
  // purge (unpaired, revoked, the agent deleted) is never written back after it.
  const latest = useRef(value);
  latest.current = value;
  const since = useRef(draftGeneration(agent.id));
  useEffect(() => {
    since.current = draftGeneration(agent.id);
    const t = setTimeout(() => saveDraft(agent.id, value, since.current), 300);
    return () => clearTimeout(t);
  }, [agent.id, value]);
  useEffect(() => () => saveDraft(agent.id, latest.current, since.current), [agent.id]);
  useEffect(() => {
    if (loaded) onChange(withUnsent(agent.id, latest.current));
  }, [agent.id, loaded]);
  // A line quoted in Review (the wide layout shows both) lands here rather than in the saved draft.
  useEffect(() => onDraftAppend(agent.id, (text) => onChange((v) => joinDraft(v, text))), [agent.id]);
  useEffect(() => {
    if (attachments.length) draftPhotos.set(agent.id, attachments);
    else draftPhotos.delete(agent.id);
  }, [agent.id, attachments]);

  const send = useCallback(() => {
    // `/rc` → `/remote-control`: agents only act on a command's full name.
    const text = expandCommandShortcut(value.trim(), agent.availableCommands ?? []);
    if (!text && !attachments.length) return;
    onChange("");
    setAttachments([]);
    storage.remove(draftKey(agent.id));
    void sendPrompt(agent.id, text, attachments, undefined, plan.mode);
    setSentAt(Date.now());
    setChosen(null);
    onSend?.();
    // Keep the keyboard up on phones so follow-ups are quick.
    ref.current?.focus({ preventScroll: true });
  }, [agent.id, agent.availableCommands, attachments, onChange, value, plan.mode, onSend]);

  /** Open the template list, remembering where the caret was (the box blurs when the sheet opens). */
  const openTemplates = () => {
    const el = ref.current;
    caret.current = el ? { start: el.selectionStart, end: el.selectionEnd } : null;
    setTemplatesOpen(true);
  };

  /** A template goes in at the caret (replacing a selection); an empty box just takes it. */
  const insertTemplate = (text: string) => {
    const at = caret.current;
    const next = insertAtCaret(latest.current, text, at?.start ?? null, at?.end ?? null);
    onChange(next.text);
    // After the sheet has closed (the page behind it is inert until then).
    setTimeout(() => {
      const el = ref.current;
      if (!el) return;
      el.focus({ preventScroll: true });
      el.setSelectionRange(next.caret, next.caret);
    }, 220);
  };

  /** The explicit way to interrupt: stop the turn, then run this message. Asks first. */
  const stopping = useRef(false);
  const stopAndSend = async () => {
    const text = expandCommandShortcut(value.trim(), agent.availableCommands ?? []);
    if ((!text && !attachments.length) || stopping.current) return;
    // One at a time: a second tap while the question is up would ask, and stop the turn, twice.
    stopping.current = true;
    try {
      await stopThenSend(text);
    } finally {
      stopping.current = false;
    }
  };
  const stopThenSend = async (text: string) => {
    const ok = await confirmAction({
      title: "Stop the current turn?",
      body: `${name} stops what it's doing and runs this message instead.`,
      confirmLabel: "Stop & send",
      destructive: true,
    });
    if (!ok) return;
    // Emptied first, as `send` does: what is typed while it goes out is the next message.
    onChange("");
    setAttachments([]);
    storage.remove(draftKey(agent.id));
    void sendPrompt(agent.id, text, attachments, undefined, "interrupt");
    setSentAt(Date.now());
    setChosen(null);
    onSend?.();
  };

  const editQueued = useCallback(
    async (q: QueuedPrompt) => {
      const removed = await removeQueued(agent.id, q.id);
      if (!removed) return;
      const { text, attachments: photos } = removed;
      // Functional updates: the user may have typed while the request was out.
      if (text) onChange((v) => (v.trim() ? `${text}\n\n${v}` : text));
      if (photos.length) {
        let dropped = 0;
        setAttachments((cur) => {
          const merged = mergeAttachments(cur, photos);
          dropped = merged.dropped;
          return merged.list;
        });
        queueMicrotask(() => {
          if (dropped) toastError("Some photos weren't restored", new Error(`You can attach up to ${MAX_ATTACHMENTS} photos.`));
        });
      }
      ref.current?.focus({ preventScroll: true });
    },
    [agent.id],
  );

  // Publish our height so the "Latest" button and toasts sit just above us.
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = root.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const set = () => {
      document.documentElement.style.setProperty("--composer-h", `${Math.round(el.getBoundingClientRect().height)}px`);
      document.documentElement.style.setProperty("--composer-safe", "0px");
    };
    const ro = new ResizeObserver(set);
    ro.observe(el);
    set();
    return () => {
      ro.disconnect();
      document.documentElement.style.setProperty("--composer-h", "0px");
      document.documentElement.style.removeProperty("--composer-safe");
    };
  }, []);

  return (
    <div
      ref={root}
      data-composer
      className="chrome sticky z-20 border-t border-line/70 pb-[max(10px,var(--safe-bottom-kb))]"
      style={{ bottom: "var(--kb, 0px)" }}
    >
      {/* Content fades out above the box instead of being cut off mid-line. */}
      <div className="pointer-events-none absolute inset-x-0 -top-5 h-5 bg-gradient-to-t from-base to-transparent" aria-hidden />
      {banner}
      <QueueStack agent={agent} onEdit={editQueued} />
      {commands.length > 0 && (
        <div className="mx-auto w-full max-w-[860px] px-safe pt-2">
          <ul
            aria-label="Slash commands"
            className="max-h-[232px] overflow-y-auto overscroll-contain rounded-2xl border border-line-strong bg-card py-1 shadow-[0_-12px_32px_-16px_var(--pop-shadow)]"
          >
            {commands.map((c) => (
              <li key={c.name}>
                <button
                  type="button"
                  onClick={() => {
                    onChange(insertCommand(c));
                    ref.current?.focus({ preventScroll: true });
                  }}
                  className="press-row flex min-h-11 w-full items-baseline gap-2 px-3.5 py-2 text-left"
                >
                  <span className="shrink-0 font-mono text-body text-accent">/{c.name.replace(/^\//, "")}</span>
                  {c.hint && <span className="shrink-0 font-mono text-caption text-steel">{c.hint}</span>}
                  {c.description && <span className="min-w-0 flex-1 truncate text-body text-muted">{c.description}</span>}
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
      <AttachmentTray
        attachments={attachments}
        onRemove={(i) => setAttachments((a) => a.filter((_, j) => j !== i))}
        className="mx-auto w-full max-w-[860px] px-safe pt-3 pr-3"
      />
      {busy && canSend && plan.note && (
        <div className="mx-auto flex w-full max-w-[860px] items-center gap-1 px-safe pt-1.5" role="group" aria-label="How to send while the agent works">
          <p className="min-w-0 flex-1 truncate pl-1 text-caption text-steel">{plan.note}</p>
          {plan.canToggle && (
            <button
              type="button"
              onClick={() => setChosen(plan.mode === "deliver" ? "queue" : "deliver")}
              className="press relative inline-flex h-11 shrink-0 items-center rounded-lg px-2 text-body font-semibold text-accent"
            >
              {plan.mode === "deliver" ? "Queue instead" : "Send now"}
            </button>
          )}
          <button type="button" onClick={() => void stopAndSend()} className="press relative inline-flex h-11 shrink-0 items-center rounded-lg px-2 text-body font-semibold text-warn">
            Stop &amp; send
          </button>
        </div>
      )}
      {tools !== undefined ? (
        <form
          aria-label="Reply"
          className={cn("mx-auto w-full max-w-[860px] px-safe", busy && canSend && plan.note ? "pt-0.5" : "pt-2.5")}
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          {picker.element}
          <label className="sr-only" htmlFor={`composer-${agent.id}`}>
            Message {name}
          </label>
          <div className="composer-box rounded-2xl border focus-within:border-accent/60">
            <textarea
              id={`composer-${agent.id}`}
              ref={ref}
              rows={1}
              value={value}
              onChange={(e) => onChange(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Tab" && commands.length) {
                  e.preventDefault();
                  onChange(insertCommand(commands[0]));
                  return;
                }
                if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                const fine = window.matchMedia("(pointer: fine)").matches;
                if (e.metaKey || e.ctrlKey || (fine && !e.shiftKey)) {
                  e.preventDefault();
                  send();
                }
              }}
              placeholder={placeholder}
              // Return sends only with a mouse and keyboard; on touch it is a line break.
              enterKeyHint={window.matchMedia("(pointer: fine)").matches ? "send" : "enter"}
              autoComplete="off"
              autoCorrect="on"
              spellCheck
              className="block max-h-[168px] min-h-[44px] w-full resize-none bg-transparent px-4 pt-3 pb-1 text-copy leading-[21px] text-fg outline-none placeholder:text-steel"
            />
            <div className="flex items-center gap-1 px-2 pb-2">
              {/* The agent's settings (Auto first) lead, then attach and templates, as on the desktop app. */}
              {tools}
              {tools && <span className="mx-1 h-4 w-px shrink-0 bg-line" aria-hidden />}
              <AttachButton picker={picker} compact />
              {templates.length > 0 && (
                <button
                  type="button"
                  onClick={openTemplates}
                  aria-label="Insert a template"
                  className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-steel hover:bg-raised hover:text-fg"
                >
                  <Icon name="bookText" size={16} />
                </button>
              )}
              <span className="flex-1" />
              {showStop ? (
                <StopButton agentId={agent.id} cancelling={cancelling} compact />
              ) : (
                <button
                  type="submit"
                  disabled={!canSend}
                  aria-label={busy ? (plan.mode === "deliver" ? "Send into the running turn" : "Queue message") : "Send"}
                  className={cn(
                    "press inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-full",
                    canSend ? "send-glow text-accent-fg" : "bg-raised text-steel",
                  )}
                >
                  <Icon name="arrowUp" size={16} strokeWidth={2.4} />
                </button>
              )}
            </div>
          </div>
        </form>
      ) : (
        <form
          aria-label="Reply"
          className={cn("mx-auto flex w-full max-w-[860px] items-end gap-1.5 px-safe", busy && canSend && plan.note ? "pt-0.5" : "pt-2.5")}
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          {picker.element}
          <AttachButton picker={picker} className="-ml-1.5" />
          {templates.length > 0 && (
            <button
              type="button"
              onClick={openTemplates}
              aria-label="Insert a template"
              className="press hit relative -ml-1.5 inline-flex h-12 w-10 shrink-0 items-center justify-center rounded-full text-steel active:bg-raised active:text-fg"
            >
              <Icon name="bookText" size={21} />
            </button>
          )}
          <label className="sr-only" htmlFor={`composer-${agent.id}`}>
            Message {name}
          </label>
          {/* Below 375px a little less side padding keeps "Queue a message…" whole beside the stop button. */}
          <div className="composer-box flex min-h-12 min-w-0 flex-1 items-center rounded-2xl border px-4 py-[9px] focus-within:border-accent/60 max-[374px]:px-3">
            <textarea
              id={`composer-${agent.id}`}
              ref={ref}
              rows={1}
              value={value}
              onChange={(e) => onChange(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Tab" && commands.length) {
                  e.preventDefault();
                  onChange(insertCommand(commands[0]));
                  return;
                }
                if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                const fine = window.matchMedia("(pointer: fine)").matches;
                if (e.metaKey || e.ctrlKey || (fine && !e.shiftKey)) {
                  e.preventDefault();
                  send();
                }
              }}
              placeholder={placeholder}
              // Return sends only with a mouse and keyboard; on touch it is a line break.
              enterKeyHint={window.matchMedia("(pointer: fine)").matches ? "send" : "enter"}
              autoComplete="off"
              autoCorrect="on"
              spellCheck
              // One line of placeholder: wrapped on a narrow phone, it would make the empty field two lines tall.
              className="block max-h-[168px] w-full resize-none bg-transparent text-title leading-[22px] text-fg outline-none placeholder:truncate placeholder:text-steel"
            />
          </div>
          {showStop ? (
            <StopButton agentId={agent.id} cancelling={cancelling} />
          ) : (
            <button
              type="submit"
              disabled={!canSend}
              aria-label={busy ? (plan.mode === "deliver" ? "Send into the running turn" : "Queue message") : "Send"}
              className={cn(
                "press inline-flex h-12 w-12 shrink-0 items-center justify-center rounded-full",
                canSend ? "send-glow text-accent-fg" : "bg-raised text-steel",
              )}
            >
              <Icon name="arrowUp" size={22} strokeWidth={2.2} />
            </button>
          )}
        </form>
      )}
      <TemplateSheet open={templatesOpen} templates={templates} onClose={() => setTemplatesOpen(false)} onInsert={insertTemplate} />
    </div>
  );
});

/**
 * Stop takes two taps: the first arms it for a few seconds (a note above says so), the second stops
 * the turn. A stray tap (or one meant for Send) never ends a turn on its own.
 */
function StopButton({ agentId, cancelling, compact = false }: { agentId: string; cancelling: boolean; compact?: boolean }) {
  const [armedAt, setArmedAt] = useState<number | null>(null);
  useEffect(() => {
    if (armedAt === null) return;
    const t = setTimeout(() => setArmedAt(null), STOP_ARM_MS);
    return () => clearTimeout(t);
  }, [armedAt]);
  const armed = armedAt !== null && !cancelling;
  const onClick = () => {
    const now = Date.now();
    const what = stopTap(armedAt, now);
    if (what === "arm") setArmedAt(now);
    else if (what === "stop") {
      setArmedAt(null);
      void cancelTurn(agentId);
    }
  };
  // The button keeps its size when armed: the message box beside it must not move under the finger.
  return (
    <span className="relative inline-flex shrink-0">
      {armed && (
        <span
          aria-hidden
          className="animate-fade pointer-events-none absolute right-0 bottom-full mb-2 rounded-lg border border-err/40 bg-card px-2.5 py-1 text-body leading-5 font-medium whitespace-nowrap text-err shadow-[0_8px_24px_-12px_var(--pop-shadow)]"
        >
          Tap again to stop
        </span>
      )}
      <button
        type="button"
        onClick={onClick}
        disabled={cancelling}
        aria-label={armed ? "Tap again to stop the current turn" : "Stop the current turn"}
        className={cn(
          "press inline-flex items-center justify-center rounded-full border text-err disabled:opacity-60",
          compact ? "h-8 w-8" : "h-12 w-12",
          armed ? "border-err bg-err/25" : "border-err/40 bg-err/12",
        )}
      >
        {cancelling ? <Spinner size={compact ? 14 : 18} /> : <Icon name="stop" size={compact ? 15 : 20} />}
      </button>
    </span>
  );
}

/** Messages waiting behind the current turn: one row (count, state) that opens into the list with labelled actions. */
function QueueStack({ agent, onEdit }: { agent: Agent; onEdit: (q: QueuedPrompt) => void }) {
  const server = agent.queue ?? NO_QUEUE;
  const pending = useStore((s) => s.pendingPrompts[agent.id] ?? NO_PENDING);
  // Messages just queued from here wait in the list at once (with their actions off) until Kvistcode lists them,
  // so a send lands where it stays instead of passing through the conversation first.
  const sending = useMemo(() => queueSending(pending, server), [pending, server]);
  const queue = useMemo(
    () => (sending.length ? [...server, ...sending.map((p): QueuedPrompt => ({ id: p.id, text: p.text, attachments: p.attachments.length }))] : server),
    [server, sending],
  );
  const unsent = useMemo(() => new Set(sending.map((p) => p.id)), [sending]);
  const [expanded, setExpanded] = useState(false);
  const busy = useStore((s) => s.busy);
  const count = queue.length;
  // An empty queue starts collapsed next time.
  useEffect(() => {
    if (!count) setExpanded(false);
  }, [count]);
  if (!count) return null;
  const open = expanded;
  // Held at a spending / turn limit: the hold card above is the one way on ("Continue once" runs the queue,
  // "Raise" lifts the limit). A second "Resume queue" beside it would run the head past the limit unannounced.
  const held = !!agent.budgetHold;
  const clearAll = (
    <button
      type="button"
      onClick={async () => {
        const ok = await confirmAction({
          title: `Clear ${count} queued messages?`,
          body: "They'll be removed without running.",
          confirmLabel: "Clear all",
          destructive: true,
        });
        if (ok) void clearQueue(agent.id);
      }}
      className="press relative inline-flex h-11 shrink-0 items-center rounded-lg px-2.5 text-body font-semibold text-muted"
    >
      Clear all
    </button>
  );
  return (
    <section aria-label="Queued messages" className="mx-auto w-full max-w-[860px] px-safe pt-2">
      <div className="flex items-center rounded-xl border border-line bg-card edge">
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          aria-expanded={open}
          className="press-row flex h-11 min-w-0 flex-1 items-center gap-2 rounded-xl pr-2 pl-3 text-left text-body"
        >
          <Icon name="clock" size={15} className="shrink-0 text-steel" />
          <span className="shrink-0 font-semibold text-fg">{count} queued</span>
          {agent.queuePaused ? (
            <span className="min-w-0 truncate font-medium text-warn">{held ? "Held at the limit" : "Queue paused"}</span>
          ) : (
            <span className="min-w-0 truncate text-steel">
              {count === 1 || open ? "Runs after this turn" : queue[0].text.trim() || "Photos"}
            </span>
          )}
          <Icon name="chevronDown" size={16} className={cn("ml-auto shrink-0 text-steel transition-transform duration-150", open && "rotate-180")} />
        </button>
        {open && count >= 2 && !agent.queuePaused && clearAll}
        {showResumeQueue(agent) && (
          <button
            type="button"
            onClick={() => void resumeQueue(agent.id)}
            disabled={!!busy[`queue-resume:${agent.id}`]}
            className="press relative mr-1 inline-flex h-11 shrink-0 items-center rounded-lg px-2.5 text-body font-semibold text-accent disabled:opacity-50"
          >
            Resume queue
          </button>
        )}
      </div>
      {open && (
        <div className="animate-fade mt-1.5">
          <ul className="max-h-[min(30dvh,260px)] space-y-1.5 overflow-y-auto overscroll-contain">
            {queue.map((q) => (
              <QueueItem key={q.id} agent={agent} q={q} sending={unsent.has(q.id) || !!busy[`queue:${q.id}`]} onEdit={onEdit} />
            ))}
          </ul>
          {count >= 2 && agent.queuePaused && clearAll}
        </div>
      )}
    </section>
  );
}

const QUEUE_ACTION = "press relative inline-flex h-11 min-w-0 flex-1 items-center justify-center rounded-lg px-1 text-body font-semibold whitespace-nowrap active:bg-raised disabled:opacity-50";

/** One queued message with its labelled actions: Send now, Stop & send, Edit, Remove. */
function QueueItem({ agent, q, sending, onEdit }: { agent: Agent; q: QueuedPrompt; sending: boolean; onEdit: (q: QueuedPrompt) => void }) {
  // Send now never stops the turn: agents that take messages mid-turn get it in the running turn; for
  // the rest (and slash commands, which only work at the start of a turn) it goes first in line and
  // runs when the turn ends. Stopping is the separate, confirmed "Stop & send".
  const working = isBusy(agent.status);
  const isCommand = q.text.trimStart().startsWith("/");
  const delivers = !!agent.steerable && !isCommand;
  const sendTitle = !working
    ? "Send now"
    : delivers
      ? "Send now (adds it to the running turn, nothing is stopped)"
      : "Run next (first in line, read as soon as the current turn ends; nothing is stopped)";
  return (
    <li className="animate-fade rounded-2xl border border-line-strong bg-card px-3.5 pt-2.5 pb-1 edge">
      <p className="line-clamp-2 text-copy break-words text-fg">{q.text || "(photos only)"}</p>
      {q.attachments > 0 && (
        <span className="mt-0.5 inline-flex items-center gap-1 text-caption text-steel">
          <Icon name="image" size={13} />
          {q.attachments === 1 ? "1 photo" : `${q.attachments} photos`}
        </span>
      )}
      <div className="-mx-2 mt-1 flex items-center border-t border-line/60 pt-0.5">
        <button
          type="button"
          onClick={() => void sendQueuedNow(agent.id, q.id)}
          disabled={sending}
          title={sendTitle}
          aria-label={sendTitle}
          className={cn(QUEUE_ACTION, "text-accent")}
        >
          {sending ? <Spinner size={15} /> : working && !delivers ? "Run next" : "Send now"}
        </button>
        {working && (
          <button
            type="button"
            onClick={async () => {
              const ok = await confirmAction({
                title: "Stop the current turn?",
                body: "The agent stops what it's doing and runs this message instead.",
                confirmLabel: "Stop & send",
                destructive: true,
              });
              if (ok) void sendQueuedNow(agent.id, q.id, true);
            }}
            disabled={sending}
            title="Stops the current turn and runs this instead"
            className={cn(QUEUE_ACTION, "text-warn")}
          >
            Stop &amp; send
          </button>
        )}
        <button type="button" onClick={() => onEdit(q)} disabled={sending} className={cn(QUEUE_ACTION, "text-muted")}>
          Edit
        </button>
        <button type="button" onClick={() => void removeWithUndo(agent.id, q.id)} disabled={sending} className={cn(QUEUE_ACTION, "text-muted")}>
          Remove
        </button>
      </div>
    </li>
  );
}
