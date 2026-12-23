import { AudioLines } from "lucide-react";
import { useState } from "react";
import { DictateButton } from "@/components/DictateButton";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Tooltip } from "@/components/ui/tooltip";
import { DesktopOnly } from "@/components/ui/Unavailable";
import { useShortcutCaps } from "@/hooks/useShortcutMap";
import { isLive } from "@/lib/voiceAssistant";
import { cn } from "@/lib/utils";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { toggleVoiceAssistant, useVa } from "@/store/voiceAssistant";

/** True when a voice-assistant session can start: enabled and paid for by an OpenAI API-key account. */
export function useVaReady(): boolean {
  const va = useApp((s) => s.settings?.voiceAssistant);
  const accounts = useApp((s) => s.accounts);
  return (
    !!va?.enabled &&
    !!va.accountId &&
    accounts.some((a) => a.id === va.accountId && a.provider === "codex" && a.authKind === "api_key")
  );
}

/**
 * The two round voice buttons that sit left of a composer's send button: on-device dictation and
 * the GPT voice assistant. Never wraps or shrinks.
 */
export function ComposerVoiceButtons({
  onText,
  className,
}: {
  onText: (text: string, autoSend: boolean) => void;
  className?: string;
}) {
  return (
    // One segmented control: on-device dictation | GPT voice.
    <div
      role="group"
      aria-label="Voice input"
      className={cn(
        "inline-flex h-7 shrink-0 items-center gap-px rounded-lg p-px",
        className,
      )}
    >
      <DictateButton onText={onText} round />
      <DesktopOnly capability="voice">
        <VoiceAssistantComposerButton />
      </DesktopOnly>
    </div>
  );
}

function VoiceAssistantComposerButton() {
  const live = useVa((s) => isLive({ phase: s.phase }));
  const paused = useVa((s) => s.phase === "paused");
  const elsewhere = useVa((s) => isLive(s) && !s.here);
  const ready = useVaReady();
  const [help, setHelp] = useState(false);

  const cls = cn(
    "relative inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
    live
      ? "bg-accent/15 text-accent"
      : "text-accent hover:bg-accent/15",
  );
  const icon = (
    <AudioLines className={cn("h-3.5 w-3.5", live && "animate-pulse motion-reduce:animate-none")} aria-hidden />
  );
  const shortcut = useShortcutCaps("voice");
  const shortcutLabel = shortcut?.join("+") ?? "";
  const label = elsewhere
    ? "Move the voice assistant to this window"
    : paused
      ? "Unmute voice assistant"
      : live
        ? "End voice assistant"
        : "Talk to Kvistcode out loud (GPT voice). To type by voice, use the microphone.";

  if (!ready && !live) {
    return (
      <Popover open={help} onOpenChange={setHelp}>
        <Tooltip content={label} shortcut={shortcut}>
          <PopoverTrigger asChild>
            <button
              type="button"
              className={cls}
              aria-label={
                shortcutLabel
                  ? `Talk to Kvistcode, GPT voice (${shortcutLabel}). Needs setup`
                  : "Talk to Kvistcode, GPT voice. Needs setup"
              }
              aria-haspopup="dialog"
              aria-expanded={help}
              aria-keyshortcuts={shortcutLabel || undefined}
            >
              {icon}
            </button>
          </PopoverTrigger>
        </Tooltip>
        <PopoverContent side="top" align="end" className="w-64">
          <div className="text-body font-medium text-fg">Voice assistant needs setup</div>
          <p className="mt-1 text-caption leading-[20px] text-muted">
            Talking to Kvistcode uses OpenAI's realtime voice. Turn it on and pick an OpenAI API-key account to pay for
            sessions.
          </p>
          <Button
            size="sm"
            variant="primary"
            className="mt-2.5 w-full"
            onClick={() => {
              setHelp(false);
              useUi.getState().openSettings("assistant");
            }}
          >
            Open Voice assistant settings
          </Button>
        </PopoverContent>
      </Popover>
    );
  }

  return (
    <Tooltip content={label} shortcut={shortcut}>
      <button
        type="button"
        onClick={toggleVoiceAssistant}
        className={cls}
        aria-label={
          elsewhere || paused || live
            ? label
            : shortcutLabel
              ? `Talk to Kvistcode, GPT voice (${shortcutLabel})`
              : "Talk to Kvistcode, GPT voice"
        }
        aria-pressed={live}
        aria-keyshortcuts={shortcutLabel || undefined}
      >
        {icon}
      </button>
    </Tooltip>
  );
}
