import type { ReactNode } from "react";
import { reconnectNow } from "@/lib/controller";
import { useDelayed } from "@/lib/hooks";
import { cn } from "@/lib/cn";
import { useStore, type Connection } from "@/lib/store";
import { Icon, Spinner } from "./Icon";

/** Sticky, translucent app header that respects the notch / status bar: at least 56px, taller when the title takes two lines. */
export function TopBar({ left, children, right, below }: { left?: ReactNode; children?: ReactNode; right?: ReactNode; below?: ReactNode }) {
  return (
    <header className="chrome sticky top-0 z-30 border-b border-line/70 pt-[var(--safe-top)]">
      <div className="mx-auto flex min-h-14 w-full max-w-[860px] items-center gap-1 py-1 pr-[max(6px,var(--safe-right))] pl-[max(6px,var(--safe-left))] [@media(orientation:landscape)_and_(max-height:500px)]:min-h-11 [@media(orientation:landscape)_and_(max-height:500px)]:py-0">
        {left}
        <div className="flex min-w-0 flex-1 items-center">{children}</div>
        {right}
      </div>
      {below}
      <ConnectionBanner />
      <div className="pointer-events-none absolute inset-x-0 top-full h-4 bg-gradient-to-b from-base to-transparent" aria-hidden />
    </header>
  );
}

const PILL: Record<Connection, { label: string; color: string }> = {
  live: { label: "Live", color: "var(--ok)" },
  connecting: { label: "Connecting", color: "var(--steel)" },
  reconnecting: { label: "Reconnecting", color: "var(--warn)" },
  offline: { label: "Offline", color: "var(--err)" },
  limited: { label: "Limited", color: "var(--warn)" },
};

export function ConnectionPill({
  className,
  compact = false,
  quiet = false,
}: {
  className?: string;
  /** Beside a title that can't give way (the agent list): below 420 px only the icon shows unless live; the banner says the rest. */
  compact?: boolean;
  /** In a screen's header: nothing while live, so it only speaks up when something is wrong. */
  quiet?: boolean;
}) {
  const connection = useStore((s) => s.connection);
  const meta = PILL[connection];
  if (quiet && connection === "live") return null;
  return (
    <span
      role="status"
      aria-label={`Connection: ${meta.label}`}
      className={cn("inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-caption font-medium", className)}
      style={{
        color: connection === "live" ? "var(--text-2)" : meta.color,
        borderColor: `color-mix(in srgb, ${meta.color} 28%, var(--border))`,
        background: `color-mix(in srgb, ${meta.color} 8%, transparent)`,
      }}
    >
      {connection === "live" ? (
        <span className="relative inline-flex h-1.5 w-1.5">
          <span className="relative h-1.5 w-1.5 rounded-full" style={{ background: meta.color }} />
        </span>
      ) : connection === "offline" ? (
        <Icon name="wifiOff" size={13} strokeWidth={2} />
      ) : (
        <Spinner size={11} />
      )}
      <span className={cn(connection === "live" ? "max-[359px]:sr-only" : compact && "max-[419px]:sr-only")}>{meta.label}</span>
    </span>
  );
}

/** Explains a lost connection once it has lasted long enough to matter. */
export function ConnectionBanner() {
  const connection = useStore((s) => s.connection);
  const note = useStore((s) => s.connectionNote);
  const ready = useStore((s) => s.stateStatus === "ready");
  const down = ready && (connection === "reconnecting" || connection === "offline" || connection === "limited");
  const show = useDelayed(down, connection === "reconnecting" ? 2_500 : 0);
  if (!show || !down) return null;
  const offline = connection === "offline";
  const limited = connection === "limited";
  return (
    <div
      className={cn(
        "animate-fade flex items-center gap-2.5 border-t px-safe py-2 text-body",
        offline ? "border-err/25 bg-err/10 text-[var(--err-text-soft)]" : "border-warn/20 bg-warn/8 text-[var(--warn-text-soft)]",
      )}
      role="status"
    >
      <span className="mx-auto flex w-full max-w-[828px] items-center gap-2.5">
        {offline ? (
          <Icon name="wifiOff" size={16} className="shrink-0" />
        ) : limited ? (
          <Icon name="alert" size={16} className="shrink-0" />
        ) : (
          <Spinner size={14} className="shrink-0" />
        )}
        <span className="min-w-0 flex-1 leading-[18px]">
          {offline
            ? "You're offline. Showing the last known state."
            : limited
              ? `${note ?? "Live updates are unavailable."} Updating every 10 seconds.`
              : (note ?? "Connection lost. Reconnecting to Kvistcode…")}
        </span>
        {!offline && (
          <button type="button" onClick={reconnectNow} className="press hit relative -my-2 h-9 shrink-0 rounded-lg px-2 font-semibold text-warn">
            Retry now
          </button>
        )}
      </span>
    </div>
  );
}
