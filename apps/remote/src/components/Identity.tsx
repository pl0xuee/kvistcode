import { agentIdentity, statusMeta } from "@/lib/meta";
import { useStore } from "@/lib/store";
import type { Agent, AgentStatus } from "@/lib/types";
import { cn } from "@/lib/cn";

/**
 * Original monogram marks, identical to the desktop app (an open "C" for
 * Claude, a hex "O" for Codex, an angular "G" for Grok, two linked rings for
 * Gemini); never vendor logos.
 * Custom agents get the first letter of their name.
 */
export function ProviderMark({ provider, size }: { provider: "claude" | "codex" | "grok" | "gemini" | "opencode" | "cursor" | "local"; size: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 2.4,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  if (provider === "claude") {
    return (
      <svg {...common}>
        <path d="M17.6 7.2A7.5 7.5 0 1 0 17.6 16.8" />
        <circle cx="18.6" cy="12" r="1.5" fill="currentColor" stroke="none" />
      </svg>
    );
  }
  if (provider === "codex") {
    return (
      <svg {...common}>
        <path d="M12 3.2 19.6 7.6v8.8L12 20.8 4.4 16.4V7.6Z" />
        <circle cx="12" cy="12" r="3" />
      </svg>
    );
  }
  if (provider === "gemini") {
    return (
      <svg {...common}>
        <circle cx="9" cy="12" r="5" />
        <circle cx="15" cy="12" r="5" />
      </svg>
    );
  }
  if (provider === "opencode") {
    return (
      <svg {...common}>
        <path d="M8 5H5v14h3M16 5h3v14h-3" />
        <circle cx="12" cy="12" r="1.8" fill="currentColor" stroke="none" />
      </svg>
    );
  }
  if (provider === "cursor") {
    return (
      <svg {...common}>
        <path d="M5.5 4.5 19 11l-6.2 1.9L10.5 19Z" />
      </svg>
    );
  }
  if (provider === "local") {
    return (
      <svg {...common}>
        <rect x="6.5" y="6.5" width="11" height="11" rx="2" />
        <rect x="9.5" y="9.5" width="5" height="5" rx="0.8" />
        <path d="M9.5 3.5v3M14.5 3.5v3M9.5 17.5v3M14.5 17.5v3M3.5 9.5h3M3.5 14.5h3M17.5 9.5h3M17.5 14.5h3" />
      </svg>
    );
  }
  return (
    <svg {...common}>
      <path d="M18.4 6.6A7.6 7.6 0 1 0 19.6 13H12.6" />
      <path d="M19.6 13v5.2" />
    </svg>
  );
}

/** Provider identity chip in the provider's color. */
export function ProviderBadge({
  agent,
  size = 40,
  status,
  className,
}: {
  agent: Pick<Agent, "provider" | "customAgentId">;
  size?: number;
  /** Overlay a status dot in the corner. */
  status?: AgentStatus;
  className?: string;
}) {
  const customAgents = useStore((s) => s.customAgents);
  const id = agentIdentity(agent, customAgents);
  const radius = Math.round(size * 0.3);
  return (
    <span className={cn("relative inline-flex shrink-0", className)} style={{ width: size, height: size }}>
      <span
        role="img"
        aria-label={id.name}
        className="inline-flex h-full w-full items-center justify-center border font-semibold select-none"
        style={{
          borderRadius: radius,
          // A custom agent's colour is the user's pick, often too light for a light theme: there it leans toward the
          // text colour (--glyph-ink), like the desktop's mark.
          color: id.provider === "custom" ? `color-mix(in srgb, ${id.color} var(--glyph-ink, 100%), var(--text-1))` : id.color,
          fontSize: Math.round(size * 0.42),
          letterSpacing: "-0.02em",
          background: `color-mix(in srgb, ${id.color} 12%, var(--bg-2))`,
          borderColor: `color-mix(in srgb, ${id.color} 30%, var(--border))`,
        }}
      >
        {id.provider === "custom" ? id.letter : <ProviderMark provider={id.provider} size={Math.round(size * 0.52)} />}
      </span>
      {status && (
        <span
          className="absolute -right-[3px] -bottom-[3px] inline-flex items-center justify-center rounded-full bg-base p-[3px]"
          aria-hidden
        >
          <StatusDot status={status} size={Math.max(8, Math.round(size * 0.24))} />
        </span>
      )}
    </span>
  );
}

export function StatusDot({ status, size = 8, className, color }: { status: AgentStatus; size?: number; className?: string; /** Overrides the status's own colour. */ color?: string }) {
  const meta = { ...statusMeta(status), ...(color ? { color } : null) };
  const hollow = status === "stopped";
  return (
    <span className={cn("relative inline-flex shrink-0", className)} style={{ width: size, height: size }} aria-hidden>
      <span
        className="relative h-full w-full rounded-full"
        style={{
          background: hollow ? "transparent" : meta.color,
          border: hollow ? `1.5px solid ${meta.color}` : undefined,
        }}
      />
    </span>
  );
}

/** `label` overrides the status's own wording (an idle agent with a workflow still running). */
export function StatusText({ status, label, className }: { status: AgentStatus; label?: string; className?: string }) {
  const meta = statusMeta(status);
  const quiet = status === "idle" || status === "stopped";
  return (
    <span className={cn("font-medium", className)} style={{ color: quiet ? "var(--text-2)" : meta.color }}>
      {label ?? meta.label}
    </span>
  );
}

export function AccountDot({ color, size = 8 }: { color: string; size?: number }) {
  return (
    <span
      className="inline-block shrink-0 rounded-full"
      style={{ width: size, height: size, background: color, boxShadow: "inset 0 0 0 1px rgba(0,0,0,0.25)" }}
      aria-hidden
    />
  );
}
