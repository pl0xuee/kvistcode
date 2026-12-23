import { AudioLines, X } from "lucide-react";
import { Tooltip } from "@/components/ui/tooltip";
import { DesktopOnly } from "@/components/ui/Unavailable";
import { isLive } from "@/lib/voiceAssistant";
import { cn, isMac, modKey } from "@/lib/utils";
import { useUi } from "@/store/ui";
import { toggleVoiceAssistant, useVa } from "@/store/voiceAssistant";
import { useWake } from "@/store/wake";
import { useVaReady } from "./ComposerVoiceButtons";

/** What pressing the talk button does right now, and how to say it. */
function useTalk() {
  const phase = useVa((s) => s.phase);
  const ready = useVaReady();
  const live = isLive({ phase });
  const paused = phase === "paused";
  // On kvistcode-server another browser window can have the session: pressing brings it here.
  const elsewhere = useVa((s) => isLive(s) && !s.here);
  const working = useVa((s) => s.working !== null);
  const label = elsewhere ? "Talk here" : paused ? "Unmute" : live ? "End" : "Talk to Kvistcode";
  const status = elsewhere
    ? "Talk here"
    : paused
      ? "Muted"
      : phase === "speaking"
        ? "Speaking…"
        : phase === "connecting"
          ? "Connecting…"
          : phase === "thinking" || (live && working)
            ? "Working…"
            : live
              ? "Listening…"
              : null;
  // Not set up yet: take people to the setting instead of failing quietly.
  const press = () => (!ready && !live ? useUi.getState().openSettings("assistant") : toggleVoiceAssistant());
  return { phase, ready, live, paused, elsewhere, label, status, press };
}

/**
 * The title-bar button for the GPT voice assistant. It is a labelled pill, not an icon, because
 * talking to Kvistcode is a main way to use it. `compact` drops the words on narrow windows.
 */
export function VoiceAssistantButton({ compact = false }: { compact?: boolean }) {
  return (
    <DesktopOnly capability="voice" side="bottom">
      <VoiceAssistantPill compact={compact} />
    </DesktopOnly>
  );
}

function VoiceAssistantPill({ compact }: { compact: boolean }) {
  const { live, paused, elsewhere, label, status, press, ready } = useTalk();
  const text = live ? (compact ? null : status) : compact ? "Talk" : label;
  // While the wake phrase is being listened for, say so: the microphone is open.
  const wakePhrase = useWake((s) => (s.status?.state === "listening" && !live ? s.status.phrase : null));
  const tip =
    !ready && !live
      ? "Set up the voice assistant"
      : elsewhere
        ? "The voice assistant is in another window: move it here"
        : paused
          ? "Unmute the voice assistant"
          : live
            ? "End the voice assistant"
            : "Talk to Kvistcode: ask for anything out loud";
  return (
    <Tooltip
      content={
        wakePhrase ? (
          <span className="flex flex-col">
            <span>{tip}</span>
            <span className="text-muted">Say “{wakePhrase}” to start</span>
          </span>
        ) : (
          tip
        )
      }
      shortcut={[modKey, "⇧", "A"]}
      side="bottom"
    >
      <button
        type="button"
        onClick={press}
        aria-label={
          elsewhere
            ? "Move the voice assistant to this window"
            : paused
              ? "Unmute voice assistant"
              : live
                ? "End voice assistant"
                : "Talk to Kvistcode, GPT voice"
        }
        aria-pressed={live}
        aria-keyshortcuts={isMac ? "Meta+Shift+A" : "Control+Shift+A"}
        className={cn(
          "relative flex h-[26px] shrink-0 items-center gap-1.5 rounded-md border px-2 text-small transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
          live
            ? "border-accent/40 bg-accent/10 text-accent"
            : ready
              ? "border-accent/40 bg-accent/10 text-accent hover:bg-accent/15"
              : "border-transparent bg-transparent text-muted hover:bg-raised hover:text-fg",
        )}
      >
        <AudioLines
          className={cn("h-3.5 w-3.5", live && !paused && "animate-pulse motion-reduce:animate-none")}
          aria-hidden
        />
        {text && <span className="whitespace-nowrap">{text}</span>}
        {wakePhrase && (
          <span aria-hidden className="absolute -right-0.5 -top-0.5 h-2 w-2 rounded-full bg-ok ring-2 ring-panel" />
        )}
      </button>
    </Tooltip>
  );
}

/**
 * A big "Talk to Kvistcode" call to action for the home screen. Before voice is set up it can be
 * dismissed (`onDismiss`); the title-bar Talk button stays as the way in.
 */
export function TalkHero({ onDismiss }: { onDismiss?: () => void }) {
  return (
    <DesktopOnly capability="voice" className="flex min-w-0 flex-1">
      <TalkHeroButton onDismiss={onDismiss} />
    </DesktopOnly>
  );
}

function TalkHeroButton({ onDismiss }: { onDismiss?: () => void }) {
  const { live, paused, elsewhere, label, status, press, ready } = useTalk();
  const dismissable = !!onDismiss && !ready && !live;
  return (
    <div className="relative flex min-w-0 flex-1">
      <button
        type="button"
        onClick={press}
        aria-pressed={live}
        className={cn(
          "group flex min-w-0 flex-1 items-center gap-3 rounded-xl border px-3.5 py-2.5 text-left transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
          dismissable && "pr-11",
          live
            ? "border-accent/60 bg-accent/10"
            : "border-line bg-card/70 edge hover:border-accent/50 hover:bg-accent/[0.06]",
        )}
      >
        <span
          className={cn(
            "flex h-9 w-9 shrink-0 items-center justify-center rounded-full transition-colors",
            live
              ? "bg-accent text-accent-fg"
              : "bg-accent/15 text-accent group-hover:bg-accent group-hover:text-accent-fg",
            live && !paused && "animate-pulse motion-reduce:animate-none",
          )}
        >
          <AudioLines className="h-[18px] w-[18px]" aria-hidden />
        </span>
        <span className="min-w-0">
          <span className="block truncate text-copy font-semibold">{live ? (status ?? label) : label}</span>
          <span className="block truncate text-caption text-muted">
            {live
              ? elsewhere
                ? "It is in another window. Press to move it here"
                : paused
                  ? "Press to unmute"
                  : "Press to end"
              : ready
                ? "Start agents, check on them and jump around by voice."
                : "Set up voice with an OpenAI key to talk to your agents."}
          </span>
        </span>
      </button>
      {dismissable && (
        <Tooltip content="Hide. Talk stays in the title bar.">
          <button
            type="button"
            onClick={onDismiss}
            aria-label="Hide the voice card"
            className="absolute right-2 top-1/2 flex h-7 w-7 -translate-y-1/2 items-center justify-center rounded-md text-steel transition-colors hover:bg-raised hover:text-fg focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent"
          >
            <X className="h-3.5 w-3.5" aria-hidden />
          </button>
        </Tooltip>
      )}
    </div>
  );
}
