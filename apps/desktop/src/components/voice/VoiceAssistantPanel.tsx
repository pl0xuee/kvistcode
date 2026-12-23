import { Check, Mic, MicOff, RefreshCw, RotateCcw, ShieldQuestion, Square, X } from "lucide-react";
import { useEffect, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Tooltip } from "@/components/ui/tooltip";
import { AssistantBilling } from "@/components/usage/BillingSummary";
import { inTerminal } from "@/hooks/useGlobalShortcuts";
import { useShortcutCaps } from "@/hooks/useShortcutMap";
import { describeScreen } from "@/lib/describeScreen";
import { tileIdsFor } from "@/lib/helpers";
import {
  endedText,
  endingLabel,
  formatCost,
  formatElapsed,
  isLive,
  modelName,
  PHASE_LABEL,
} from "@/lib/voiceAssistant";
import { cn, isEditableTarget } from "@/lib/utils";
import {
  answerVaConfirm,
  connectVoiceAssistant,
  escapeVoiceAssistant,
  extendVoiceAssistant,
  resyncScreen,
  setVaMuted,
  startVoiceAssistant,
  stopVoiceAssistant,
  talkHere,
  useVa,
} from "@/store/voiceAssistant";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { connectWakeStatus, useWake } from "@/store/wake";
import { VoiceLog } from "./VoiceLog";
import { TONE, VoiceOrb } from "./VoiceOrb";
import { VoiceType } from "./VoiceType";
import { usePanelDrag } from "./usePanelDrag";

/** Floating voice-assistant panel (bottom right). Mount once; it also owns the event subscription. */
export function VoiceAssistantPanel() {
  useEffect(() => connectVoiceAssistant(), []);
  // The wake phrase status is shared (the title-bar button and Settings show it): follow it from here too.
  useEffect(() => connectWakeStatus(), []);
  const visible = useVa((s) => s.visible);
  return visible ? <PanelBody /> : null;
}

/** The orb with the live level: apart, so that a new level (every 60 ms) redraws nothing else. */
function LiveOrb() {
  const phase = useVa((s) => s.phase);
  const level = useVa((s) => (s.phase === "speaking" ? s.outputLevel : s.inputLevel));
  return <VoiceOrb phase={phase} level={level} size={48} />;
}

function PanelBody() {
  const phase = useVa((s) => s.phase);
  const message = useVa((s) => s.message);
  const working = useVa((s) => s.working);
  const ending = useVa(endingLabel);
  const endedReason = useVa((s) => s.endedReason);
  const here = useVa((s) => s.here);
  const needsClick = useVa((s) => s.needsClick);
  const empty = useVa((s) => s.log.length === 0);
  const elapsed = useVa((s) => s.elapsedSecs);
  const cost = useVa((s) => s.costUsd);
  const model = useVa((s) => s.model);
  const notice = useVa((s) => s.notice);
  const confirms = useVa((s) => s.confirms);
  const dismiss = useVa((s) => s.dismiss);
  const live = isLive({ phase });
  const paused = phase === "paused";
  const { wrapRef, moved, reset, dragArea, gripKeys } = usePanelDrag();
  const confirming = live && confirms.length > 0;
  // The top edge takes the phase colour (a static fill: never animated).
  const tone = confirming ? TONE.listening : TONE[phase];

  const voiceShortcut = useShortcutCaps("voice")?.join("+");
  const wakePhrase = useWake((s) => (s.status?.state === "listening" ? s.status.phrase : null));
  const firstConfirm = confirms[0]?.id ?? null;

  // Enter confirms and Esc cancels the pending action; otherwise Esc ends the session
  // (unless something else, like the composer, wants the key).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      if (e.key !== "Escape" && e.key !== "Enter") return;
      // Typing somewhere keeps its keys, except in an empty field where they'd do nothing (never a terminal).
      const t = e.target;
      if (inTerminal(t)) return;
      // The assistant's own text field: neither key may answer a card from there.
      if (t instanceof Element && t.closest("[data-va-type]")) return;
      const emptyField = (t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement) && t.value === "";
      if (isEditableTarget(t) && !(firstConfirm && emptyField)) return;
      // When a confirmation card is elevated above a modal (e.g. ReviewSheet), Enter/Esc answer it
      // before the underlying dialog sees Escape.
      if (
        !firstConfirm &&
        document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')
      )
        return;
      if (e.key === "Enter") {
        // A focused button or link handles Enter itself.
        if (!firstConfirm || (e.target instanceof Element && e.target.closest("button, a, [role='button']"))) return;
        e.preventDefault();
        e.stopPropagation();
        answerVaConfirm(firstConfirm, true);
        return;
      }
      e.preventDefault();
      if (firstConfirm) {
        e.stopPropagation();
        answerVaConfirm(firstConfirm, false);
      } else void escapeVoiceAssistant();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [firstConfirm]);

  return (
    <div
      ref={wrapRef}
      data-voice-panel
      // A pending action must stay answerable over a modal (like the diff review the assistant can
      // open): above its scrim, and clickable although the modal turns pointer events off elsewhere.
      className={cn(
        "group/drag fixed bottom-[var(--composer-clear,1rem)] right-4 w-[360px] max-w-[calc(100vw-2rem)]",
        confirming ? "pointer-events-auto z-[60]" : "z-40",
      )}
      style={{ willChange: "transform" }}
    >
      <section
        role="region"
        aria-label="Voice assistant"
        className={cn(
          "view-enter relative flex flex-col overflow-hidden rounded-2xl border bg-panel shadow-xl edge-strong",
          confirming ? "border-accent/60" : "border-line-strong",
        )}
      >
        <span
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 top-0 h-[2px] transition-colors duration-150"
          style={{ background: tone }}
        />
        <div
          {...dragArea}
          className="cursor-grab touch-none select-none group-data-[dragging=true]/drag:cursor-grabbing"
        >
          <div className="relative flex h-5 items-center justify-center">
            <Tooltip content="Drag to move. Double-click to put it back." side="top">
              <button
                type="button"
                data-grip
                aria-label="Move voice assistant"
                {...gripKeys}
                className="group flex h-5 w-20 cursor-grab items-center justify-center rounded-md outline-none focus-visible:ring-2 focus-visible:ring-accent/70"
              >
                <span className="h-1 w-9 rounded-full bg-line-strong/60 transition-colors group-hover:bg-steel group-focus-visible:bg-accent" />
              </button>
            </Tooltip>
            {moved && (
              <Tooltip content="Put it back" side="top">
                <button
                  type="button"
                  aria-label="Reset position"
                  onClick={reset}
                  className="absolute right-2.5 top-1 inline-flex size-4 cursor-pointer items-center justify-center rounded text-steel transition-colors hover:text-fg focus-visible:ring-2 focus-visible:ring-accent/70"
                >
                  <RotateCcw className="size-3" />
                </button>
              </Tooltip>
            )}
          </div>
          <div className={cn("flex items-center gap-3 px-4 pt-0.5 max-[400px]:gap-2", live ? "pb-1.5" : "pb-3.5")}>
            <LiveOrb />
            <div className="min-w-0 flex-1">
              <div
                className={cn(
                  "whitespace-nowrap text-copy font-medium leading-[20px]",
                  phase === "error" ? "text-err" : "text-fg",
                )}
                role="status"
                aria-live="polite"
              >
                {confirming ? "Needs your OK" : phase === "off" ? "Ended" : PHASE_LABEL[phase]}
              </div>
              <div className="mt-0.5 flex items-center gap-1.5 whitespace-nowrap text-meta leading-[16px] text-steel">
                {live || elapsed > 0 ? (
                  <>
                    <span className="tabular">{formatElapsed(elapsed)}</span>
                    <span aria-hidden="true">·</span>
                    <Tooltip
                      content="Estimate from the usage OpenAI reports. Your OpenAI bill is what counts."
                      side="top"
                    >
                      <span className="tabular cursor-help">
                        ~{formatCost(cost)}
                        {!paused && " est."}
                      </span>
                    </Tooltip>
                  </>
                ) : null}
              </div>
            </div>
            {live && !here ? (
              <div className="flex items-center gap-1">
                <Button variant="primary" size="sm" onClick={talkHere}>
                  <Mic /> Talk here
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Hide"
                  onClick={() => useVa.setState({ visible: false })}
                >
                  <X />
                </Button>
              </div>
            ) : live ? (
              <div className="flex items-center gap-1">
                {paused ? (
                  <Button variant="warn" size="sm" onClick={() => setVaMuted(false)}>
                    <MicOff className="max-[400px]:hidden" /> Unmute
                  </Button>
                ) : (
                  <Tooltip content="Mute (pause listening)" side="top">
                    <Button variant="ghost" size="sm" aria-label="Mute microphone" onClick={() => setVaMuted(true)}>
                      <Mic className="max-[400px]:hidden" /> Mute
                    </Button>
                  </Tooltip>
                )}
                <Tooltip content="End (Esc)" side="top">
                  <Button
                    variant="danger"
                    size="sm"
                    aria-label="End voice assistant"
                    onClick={() => void stopVoiceAssistant()}
                  >
                    <Square className="!size-3 fill-current max-[400px]:hidden" /> End
                  </Button>
                </Tooltip>
              </div>
            ) : (
              <div className="flex items-center gap-1">
                <Button variant="outline" size="sm" onClick={() => void startVoiceAssistant()}>
                  <Mic /> Talk again
                </Button>
                <Button variant="ghost" size="icon-sm" aria-label="Dismiss" onClick={dismiss}>
                  <X />
                </Button>
              </div>
            )}
          </div>
          {/* Always there while live, so the panel doesn't jump when work starts. */}
          {live && (
            <div className="h-7 truncate px-4 text-meta leading-[16px] text-steel">
              {paused ? (
                "Nothing is sent to OpenAI."
              ) : working ? (
                <span data-va-working className="text-fg" title={working}>
                  {working}…
                </span>
              ) : (
                model && <span title={`Model: ${model}`}>{modelName(model)}</span>
              )}
            </div>
          )}
        </div>

        {confirming && (
          <div
            className="space-y-2.5 border-t border-accent/40 bg-accent/[0.06] px-4 pb-4 pt-3"
            role="group"
            aria-label="Confirm action"
          >
            <div className="flex items-center gap-1.5 eyebrow text-accent">
              <ShieldQuestion className="size-3.5" />
              Waiting for your OK{confirms.length > 1 ? ` (${confirms.length})` : ""}
            </div>
            {confirms.map((c, i) => (
              <div key={c.id} className="rounded-xl border border-accent/35 bg-base/60 p-3">
                <p className="selectable max-h-[120px] overflow-y-auto whitespace-pre-wrap break-words border-l-2 border-accent/70 pl-2.5 text-body leading-[19px] text-fg">
                  {c.summary}
                </p>
                <div className="max-[400px]:[&_kbd]:hidden mt-3 flex items-center gap-2">
                  <Button variant="outline" size="lg" className="flex-1" onClick={() => answerVaConfirm(c.id, false)}>
                    Cancel
                    {i === 0 && <Kbd>Esc</Kbd>}
                  </Button>
                  <Button
                    variant="primary"
                    size="lg"
                    className="flex-[1.4]"
                    onClick={() => answerVaConfirm(c.id, true)}
                  >
                    <Check /> Confirm
                    {i === 0 && <Kbd dim>Enter</Kbd>}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
        {!live && (message || endedReason !== "ended") && (
          <p
            className={cn(
              "selectable break-words border-t px-4 py-2 text-caption leading-[18px]",
              phase === "error" ? "border-err/25 bg-err/[0.06] text-err" : "border-line text-muted",
            )}
          >
            {message ?? endedText(endedReason)}
          </p>
        )}
        {live && !here && <Strip>This conversation is in another window.</Strip>}
        {live && here && needsClick && (
          <Strip>Click anywhere to continue. Your browser keeps the sound off until then.</Strip>
        )}
        {live && ending && (
          <Strip>
            <span className="min-w-0 flex-1">{ending}</span>
            <Button variant="outline" size="sm" onClick={extendVoiceAssistant}>
              Keep going
            </Button>
          </Strip>
        )}
        {notice && live && <Strip>{notice}</Strip>}
        {live && here && <SeesRow />}
        {live && <AssistantBilling className="border-t border-line px-4 py-2.5" />}
        <VoiceLog />
        {paused && (
          <p className="border-t border-line px-4 py-2.5 text-caption leading-[18px] text-steel">
            {wakePhrase
              ? `Say “${wakePhrase}” or press Unmute to go on.`
              : `Press Unmute${voiceShortcut ? ` or ${voiceShortcut}` : ""} to go on.`}
          </p>
        )}
        {live && empty && phase === "listening" && (
          <p className="border-t border-line px-4 py-2.5 text-caption leading-[18px] text-steel">
            Try “what are my agents doing?” or “start an agent in storefront to fix the flaky test”.
          </p>
        )}
        <VoiceType live={live} />
      </section>
    </div>
  );
}

/** One line that wants attention, across the panel. */
function Strip({ children }: { children: ReactNode }) {
  return (
    <div className="flex items-center gap-2 border-t border-warn/25 bg-warn/[0.06] px-4 py-2 text-caption leading-[18px] text-warn">
      {children}
    </div>
  );
}

/** What the assistant sees right now (the open agent or the screen), and a button to send it again. */
function SeesRow() {
  const view = useUi((s) => s.view);
  const agentId = useUi((s) => (s.view === "agents" ? s.selectedAgentId : null));
  const tileGroup = useUi((s) => s.tileGroup);
  const tileHelpers = useUi((s) => s.tileHelpers);
  // Only the title, folder and grid size, so an agent that is streaming does not re-render this row.
  const title = useApp((s) => (agentId ? s.agents[agentId]?.title : undefined));
  const projectPath = useApp((s) => (agentId ? s.agents[agentId]?.projectPath : undefined));
  // The same agents the assistant is told are shown together (see `reportScreen`).
  const shownCount = useApp((s) => tileIdsFor(s.agents, agentId, tileGroup, tileHelpers).length);
  const seen = describeScreen(
    { view, agentId },
    agentId && title !== undefined ? { [agentId]: { title, projectPath: projectPath ?? "" } } : {},
    shownCount,
  );
  return (
    <div className="flex items-center gap-1.5 border-t border-line px-4 py-1.5 text-meta leading-[16px] text-steel">
      <span className="shrink-0">Sees:</span>
      <Tooltip content={seen.full} side="top">
        <span className="min-w-0 flex-1 cursor-default truncate text-fg">{seen.label}</span>
      </Tooltip>
      {seen.together && <span className="shrink-0">{seen.together}</span>}
      <Tooltip content="Send the screen to the assistant again" side="top">
        <Button variant="ghost" size="icon-sm" aria-label="Send the screen again" onClick={resyncScreen}>
          <RefreshCw />
        </Button>
      </Tooltip>
    </div>
  );
}

/** A small key hint inside a button. */
function Kbd({ children, dim }: { children: string; dim?: boolean }) {
  return (
    <kbd
      className={cn(
        "ml-1 rounded border px-1 font-sans text-micro font-medium leading-[16px]",
        dim ? "border-current/30 opacity-70" : "border-line-strong text-steel",
      )}
    >
      {children}
    </kbd>
  );
}
