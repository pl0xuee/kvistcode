import { ChevronDown, ShieldAlert, ShieldCheck, Zap } from "lucide-react";
import { useState } from "react";
import { useApp } from "@/store/app";
import { PERMISSION_DESCRIPTION, PERMISSION_LABEL, type PermissionMode } from "@/lib/permissionModes";
import { canLaunchIn, MODE_NEEDS_FULL } from "@/lib/server/modeAccess";
import { cn } from "@/lib/utils";
import { DropdownMenu, DropdownMenuCheckItem, DropdownMenuContent, DropdownMenuTrigger } from "../ui/menu";
import { Tooltip } from "../ui/tooltip";

export { PERMISSION_DESCRIPTION, PERMISSION_LABEL, type PermissionMode };

/**
 * Per-launch permission mode, starting from settings.defaultPermissionMode each time the
 * launcher opens (an override isn't remembered, so the default stays the source of truth).
 */
export function usePermissionMode(): [PermissionMode, (m: PermissionMode) => void] {
  const fallback = useApp((s) => s.settings?.defaultPermissionMode ?? "ask");
  const [override, setOverride] = useState<PermissionMode | null>(null);
  return [override ?? fallback, setOverride];
}

const ORDER: PermissionMode[] = ["ask", "auto", "full"];
const ICON = { ask: ShieldCheck, auto: Zap, full: ShieldAlert } as const;

/** The mode for the launch about to happen, picked from a short menu. `compact` is just the icon. */
export function PermissionModeChip({
  value,
  onChange,
  className,
  compact = false,
}: {
  value: PermissionMode;
  onChange: (m: PermissionMode) => void;
  className?: string;
  compact?: boolean;
}) {
  const Icon = ICON[value];
  const defaultMode = useApp((s) => s.settings?.defaultPermissionMode);
  return (
    <DropdownMenu>
      <Tooltip
        content={
          <span className="block max-w-[260px] leading-snug">
            <span className="font-medium">{PERMISSION_LABEL[value]}.</span> {PERMISSION_DESCRIPTION[value]} Click to
            change for this launch; the default is in Settings → New agents.
          </span>
        }
      >
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={`Permissions: ${PERMISSION_LABEL[value]}. Click to change.`}
            className={cn(
              "inline-flex h-6 shrink-0 items-center justify-center gap-1 rounded-full border text-meta font-medium transition-colors",
              compact ? "w-7" : "px-2",
              value === "full"
                ? "border-err/40 bg-err/10 text-err hover:bg-err/15"
                : value === "auto"
                  ? "border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
                  : "border-line-strong bg-raised text-muted hover:text-fg",
              className,
            )}
          >
            <Icon className="h-3 w-3" />
            {!compact && (
              <>
                {PERMISSION_LABEL[value]}
                <ChevronDown className="h-3 w-3 opacity-70" />
              </>
            )}
          </button>
        </DropdownMenuTrigger>
      </Tooltip>
      <DropdownMenuContent className="w-80">
        {ORDER.map((m) => (
          <DropdownMenuCheckItem
            key={m}
            checked={m === value}
            disabled={!canLaunchIn(m, defaultMode)}
            onSelect={() => onChange(m)}
            description={PERMISSION_DESCRIPTION[m]}
            wrap
          >
            <span className={cn(m === "full" && "text-err")}>{PERMISSION_LABEL[m]}</span>
          </DropdownMenuCheckItem>
        ))}
        {ORDER.some((m) => !canLaunchIn(m, defaultMode)) && (
          <p className="px-2.5 pb-1 pt-1.5 text-micro leading-snug text-steel">{MODE_NEEDS_FULL}</p>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
