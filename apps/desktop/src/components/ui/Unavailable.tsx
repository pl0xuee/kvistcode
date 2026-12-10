import type { ReactNode } from "react";
import { capability, commandState, type Capability } from "@/lib/capabilities";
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
    <Tooltip content={reason} side={side}>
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
