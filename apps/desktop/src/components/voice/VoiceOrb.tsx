import { cn } from "@/lib/utils";
import type { VaPhase } from "@/lib/voiceAssistant";

export const TONE: Record<VaPhase, string> = {
  off: "var(--steel)",
  connecting: "var(--steel)",
  listening: "var(--accent)",
  thinking: "var(--warn)",
  speaking: "var(--ok)",
  paused: "var(--steel)",
  error: "var(--err)",
};

/**
 * The assistant's orb: a flat disc in the phase colour inside a 2px ring that grows with the live
 * level (your voice while listening, the assistant's while speaking). The ring moves by transform
 * only; with reduced motion it keeps its size and its opacity carries the level.
 */
export function VoiceOrb({
  phase,
  level,
  size = 64,
  className,
}: {
  phase: VaPhase;
  level: number;
  size?: number;
  className?: string;
}) {
  const tone = TONE[phase];
  const lvl = Math.min(1, Math.max(0, level));
  const busy = phase === "thinking" || phase === "connecting";
  return (
    <div
      className={cn("relative shrink-0", className)}
      style={{ width: size, height: size }}
      aria-hidden="true"
      data-phase={phase}
    >
      <span
        className="absolute inset-0 rounded-full border-2 transition-[transform,opacity] duration-100 ease-out motion-reduce:transition-none motion-reduce:[transform:none]!"
        style={{ borderColor: tone, opacity: 0.35 + lvl * 0.65, transform: `scale(${0.78 + lvl * 0.22})` }}
      />
      <span
        className={cn("absolute inset-[22%] rounded-full", busy && "animate-pulse motion-reduce:animate-none")}
        style={{ background: tone }}
      />
    </div>
  );
}
