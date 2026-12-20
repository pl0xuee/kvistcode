import { Check } from "lucide-react";
import type { AgentStatus } from "@/lib/types";
import { DONE_META, LIMITED_META, STATUS } from "@/lib/providers";
import { cn } from "@/lib/utils";

export function StatusDot({
  status,
  size = 8,
  className,
  done = false,
  limited = false,
}: {
  status: AgentStatus;
  size?: number;
  className?: string;
  /** Idle after a completed turn: a green check instead of the grey dot. */
  done?: boolean;
  /** Stopped on a usage limit: amber, not the red of an error. */
  limited?: boolean;
}) {
  done = done && status === "idle";
  const meta = done ? DONE_META : limited ? LIMITED_META : STATUS[status];
  if (done) {
    return (
      <span
        role="img"
        aria-label={meta.label}
        className={cn("inline-flex shrink-0 items-center justify-center rounded-full bg-ok/20 text-ok", className)}
        style={{ width: size + 4, height: size + 4 }}
      >
        <Check strokeWidth={3.5} style={{ width: size, height: size }} />
      </span>
    );
  }
  const pulse = status === "working" || status === "needs_permission" || status === "starting";
  // Every animated dot is its own compositor layer, and rows, pills and tile headers add up to dozens.
  // Only the prominent dot moves; small ones keep the glow plus a still ring, which still reads as active.
  const animated = pulse && size >= 8;
  // No glow: a small active dot gets a faint still ring instead, so it still reads as live.
  const still = `0 0 0 2px color-mix(in srgb, ${meta.colorVar} 28%, transparent)`;
  // "Needs you" also differs by shape, not only colour (for colour-blind eyes, and in the grid at a glance):
  // a crisp ring with a gap around the dot, where Working is a plain dot.
  const asks = status === "needs_permission";
  return (
    <span
      role="img"
      aria-label={meta.label}
      className={cn("relative inline-flex shrink-0 items-center justify-center", className)}
      style={{ width: size, height: size }}
    >
      {animated && (
        <span
          className="absolute inset-0 rounded-full animate-pulse-ring"
          style={{ background: meta.colorVar }}
          aria-hidden
        />
      )}
      <span
        className={cn("relative rounded-full", animated && status === "starting" && "animate-breathe")}
        style={{
          width: size,
          height: size,
          background: status === "stopped" ? "transparent" : meta.colorVar,
          border: status === "stopped" ? `1.5px solid ${meta.colorVar}` : undefined,
          boxShadow: pulse && !animated && !asks ? still : undefined,
          outline: asks ? `1px solid ${meta.colorVar}` : undefined,
          outlineOffset: asks ? 1 : undefined,
        }}
      />
    </span>
  );
}

export function StatusPill({
  status,
  className,
  done = false,
  label,
}: {
  status: AgentStatus;
  className?: string;
  done?: boolean;
  /** Replaces the status word ("Turn finished · Workflow 3 of 5 running"). */
  label?: string;
}) {
  done = done && status === "idle";
  const meta = done ? DONE_META : STATUS[status];
  return (
    <span
      className={cn(
        "inline-flex h-6 min-w-0 items-center gap-1.5 text-meta font-medium",
        className,
      )}
      // A dot and a word, no pill: colour only says the state.
      style={{ color: status === "idle" || status === "stopped" ? "var(--text-2)" : meta.colorVar }}
    >
      <StatusDot status={status} size={6} done={done} />
      <span className={label ? "truncate" : undefined} title={label}>
        {label ?? meta.label}
      </span>
    </span>
  );
}
