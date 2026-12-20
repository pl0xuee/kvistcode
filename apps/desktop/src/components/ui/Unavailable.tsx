import type { ReactNode } from "react";
import { CopyButton } from "@/components/CopyButton";
import { capability, commandState, fullAccessState, type Capability } from "@/lib/capabilities";
import { PAIR_FULL_COMMAND } from "@/lib/server/transport";
import { cn } from "@/lib/utils";
import { Tooltip } from "./tooltip";

/**
 * A control for something this host can't do (see lib/capabilities.ts): shown greyed out and
 * inert, with the reason as its tooltip. Where the capability is there, `children` render as is.
 */
export function DesktopOnly({
  capability: name,
  children,
  className,
  side,
}: {
  capability: Capability;
  children: ReactNode;
  className?: string;
  side?: "top" | "right" | "bottom" | "left";
}) {
  const c = capability(name);
  if (c.available) return <>{children}</>;
  return (
    <Unavailable reason={c.reason} className={className} side={side}>
      {children}
    </Unavailable>
  );
}

/**
 * A control that calls one backend command: as is where the command can be called, greyed out with
 * the reason where it can't (served by kvistcode-server: desktop-only, needs full access, or not
 * yet). It lights up by itself once the server serves the command.
 */
export function NeedsCommand({
  command,
  children,
  className,
  side,
}: {
  command: string;
  children: ReactNode;
  className?: string;
  side?: "top" | "right" | "bottom" | "left";
}) {
  const c = commandState(command);
  if (c.available) return <>{children}</>;
  return (
    <Unavailable reason={c.reason} className={className} side={side}>
      {children}
    </Unavailable>
  );
}

/**
 * A control for a setting only browsers paired with full access may change on kvistcode-server
 * (see `fullAccessState`): greyed out with the re-pairing hint for a `phone` browser, as is elsewhere.
 */
export function NeedsFullAccess({
  children,
  className,
  side,
}: {
  children: ReactNode;
  className?: string;
  side?: "top" | "right" | "bottom" | "left";
}) {
  const c = fullAccessState();
  if (c.available) return <>{children}</>;
  return (
    <Unavailable reason={c.reason} className={className} side={side}>
      {children}
    </Unavailable>
  );
}

/** For a `phone` browser on kvistcode-server, above settings it can see but not change: why, and how to get full access. */
export function NeedsFullAccessNote({ what, className }: { what: string; className?: string }) {
  if (fullAccessState().available) return null;
  return (
    <p
      role="note"
      className={cn(
        "mb-3 rounded-lg border border-warn/30 bg-warn/[0.06] px-3 py-2 text-caption leading-relaxed text-muted",
        className,
      )}
    >
      This browser was paired with phone access, so changing {what} needs full access: run{" "}
      <code className="font-mono text-fg">{PAIR_FULL_COMMAND}</code> and open its link.
    </p>
  );
}

/** `children` greyed out and inert (no clicks, no focus), with `reason` on hover and keyboard focus. */
export function Unavailable({
  reason,
  children,
  className,
  side,
}: {
  reason: string;
  children: ReactNode;
  className?: string;
  side?: "top" | "right" | "bottom" | "left";
}) {
  return (
    <Tooltip content={<ReasonText reason={reason} />} side={side}>
      <span
        tabIndex={0}
        aria-disabled="true"
        aria-label={reason}
        className={cn("inline-flex cursor-not-allowed opacity-40", className)}
      >
        <span inert className="contents">
          {children}
        </span>
      </span>
    </Tooltip>
  );
}

/** A reason that ends in a command to run shows the command as code, with a copy button. */
function ReasonText({ reason }: { reason: string }) {
  if (!reason.endsWith(PAIR_FULL_COMMAND)) return <>{reason}</>;
  return (
    <span className="max-w-[300px] leading-relaxed">
      {reason.slice(0, -PAIR_FULL_COMMAND.length).trimEnd()}
      <span className="mt-1 flex items-center gap-1">
        <code className="rounded bg-base px-1.5 py-0.5 font-mono text-fg">{PAIR_FULL_COMMAND}</code>
        <CopyButton text={PAIR_FULL_COMMAND} label="" ariaLabel="Copy the command" />
      </span>
    </span>
  );
}
