import { ArrowUpRight, Check, ChevronRight, Undo2, X } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";
import type { VaAction, VaCaption, VaRow } from "@/lib/voiceAssistant";
import { cn } from "@/lib/utils";
import { useUi } from "@/store/ui";
import { undoVaAction, useVa } from "@/store/voiceAssistant";

/** Closer to the end than this, new rows are scrolled to. */
const NEAR_END_PX = 40;

/** The conversation: what was said and done, in order, with an earlier session above it. */
export function VoiceLog() {
  const log = useVa((s) => s.log);
  const ref = useRef<HTMLDivElement>(null);
  // Someone reading further up is left there.
  const following = useRef(true);
  useEffect(() => {
    if (following.current) ref.current?.scrollTo({ top: ref.current.scrollHeight });
  }, [log]);
  if (!log.length) return null;
  let session = 0;
  return (
    <div
      ref={ref}
      role="group"
      aria-label="Conversation"
      tabIndex={0}
      onScroll={(e) => {
        const el = e.currentTarget;
        following.current = el.scrollHeight - el.scrollTop - el.clientHeight < NEAR_END_PX;
      }}
      className="selectable max-h-[min(300px,40vh)] space-y-1 overflow-y-auto overscroll-contain border-t border-line bg-base/30 px-3.5 py-3 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent/70"
    >
      {log.map((r, i) => {
        if (r.type === "session") return <SessionLine key={`session-${++session}`} at={r.at} />;
        if (r.type === "action") return <ActionRow key={`action-${r.id}`} action={r} />;
        const before: VaRow | undefined = log[i - 1];
        const first = before?.type !== "caption" || before.role !== r.role;
        return <Caption key={`${session}-${r.role}-${r.itemId}`} caption={r} first={first} top={i === 0} />;
      })}
    </div>
  );
}

function SessionLine({ at }: { at: number }) {
  return (
    <div className="flex items-center gap-2 py-1.5 text-meta leading-[16px] text-steel">
      <span aria-hidden="true" className="h-px flex-1 bg-line" />
      New conversation, {new Date(at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}
      <span aria-hidden="true" className="h-px flex-1 bg-line" />
    </div>
  );
}

const Caption = memo(function Caption({
  caption: c,
  first,
  top,
}: {
  caption: VaCaption;
  first: boolean;
  top: boolean;
}) {
  const mine = c.role === "user";
  return (
    <div className={cn("flex flex-col", mine ? "items-end" : "items-start", first && !top && "pt-1.5")}>
      {first && <span className="mb-0.5 px-1 eyebrow text-steel">{mine ? "You" : "Kvistcode"}</span>}
      <p
        className={cn(
          "max-w-[90%] whitespace-pre-wrap break-words rounded-2xl border px-3 py-1.5 text-small leading-[18px]",
          mine ? "rounded-br-md border-accent/25 bg-accent/12 text-fg" : "rounded-bl-md border-line bg-card text-fg",
          !c.done && "opacity-80",
        )}
      >
        {c.text}
      </p>
    </div>
  );
});

const PILL =
  "inline-flex h-[18px] shrink-0 cursor-pointer items-center gap-0.5 rounded-full px-2 text-micro font-medium leading-[16px] transition-colors focus-visible:ring-2 focus-visible:ring-accent/70 disabled:opacity-60";

const ActionRow = memo(function ActionRow({ action: a }: { action: VaAction }) {
  const openAgent = useUi((s) => s.openAgent);
  const [open, setOpen] = useState(false);
  const [undoing, setUndoing] = useState(false);
  const undo = () => {
    setUndoing(true);
    void undoVaAction(a.id).finally(() => setUndoing(false));
  };
  const summary = <span className={cn("min-w-0 break-words", a.undone && "line-through opacity-70")}>{a.summary}</span>;
  return (
    <div
      data-va-action={a.undone ? "undone" : a.ok ? "done" : "failed"}
      className={cn(
        "rounded-lg border px-2.5 py-1.5 text-caption leading-[18px]",
        a.ok ? "border-line bg-panel/80 text-muted" : "border-err/35 bg-err/[0.07] text-fg",
      )}
    >
      <div className="flex items-start gap-2">
        <span
          className={cn(
            "mt-px grid size-4 shrink-0 place-items-center rounded-full",
            a.undone ? "bg-raised text-steel" : a.ok ? "bg-ok/15 text-ok" : "bg-err/15 text-err",
          )}
        >
          {a.undone ? (
            <Undo2 className="size-2.5" strokeWidth={3} />
          ) : a.ok ? (
            <Check className="size-2.5" strokeWidth={3} />
          ) : (
            <X className="size-2.5" strokeWidth={3} />
          )}
          <span className="sr-only">{a.undone ? "Undone:" : a.ok ? "Done:" : "Failed:"}</span>
        </span>
        {a.detail ? (
          <button
            type="button"
            aria-expanded={open}
            title={open ? "Hide the full text" : "Show the full text"}
            onClick={() => setOpen((v) => !v)}
            className="flex min-w-0 flex-1 cursor-pointer items-start gap-1 rounded text-left transition-colors hover:text-fg focus-visible:ring-2 focus-visible:ring-accent/70"
          >
            {summary}
            <ChevronRight
              aria-hidden="true"
              className={cn("mt-[3px] size-3 shrink-0 transition-transform duration-150", open && "rotate-90")}
            />
          </button>
        ) : (
          <span className="flex min-w-0 flex-1">{summary}</span>
        )}
        {a.undone && <span className="shrink-0 text-steel">Undone</span>}
        {a.canUndo && !a.undone && (
          <button
            type="button"
            disabled={undoing}
            onClick={undo}
            aria-label={`Undo: ${a.summary}`}
            className={cn(PILL, "bg-raised text-muted hover:text-fg")}
          >
            Undo
          </button>
        )}
        {a.agentId && (
          <button
            type="button"
            onClick={() => openAgent(a.agentId!)}
            aria-label={`Open the agent: ${a.summary}`}
            className={cn(PILL, "bg-accent/12 text-accent hover:bg-accent/20")}
          >
            Open <ArrowUpRight className="size-3" />
          </button>
        )}
      </div>
      {open && a.detail && (
        <p className="mt-1.5 max-h-[160px] overflow-y-auto whitespace-pre-wrap break-words border-l-2 border-line-strong pl-2.5 text-fg">
          {a.detail}
        </p>
      )}
    </div>
  );
});
