import { GitBranch, GitMerge, TriangleAlert } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";
import { api } from "@/lib/api";
import { pluralize } from "@/lib/format";
import { updateBranchPrompt } from "@/lib/gitResults";
import type { Agent, BaseDrift } from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { refreshDrift, useDrift } from "@/store/drift";
import { Button } from "../ui/button";
import { Spinner } from "../ui/misc";
import { Popover, PopoverContent, PopoverTrigger } from "../ui/popover";

/** "main moved 3 commits": the short line for a base that has moved on. */
export function driftLabel(drift: BaseDrift): string {
  return `${drift.base} moved ${pluralize(drift.behind, "commit")}`;
}

const BUSY = new Set<Agent["status"]>(["starting", "working", "needs_permission"]);

/**
 * "Update branch": merges the base in when that's clean and the agent has nothing open; otherwise
 * asks the agent to do it (and resolve the conflicts), the way a failed merge does.
 */
export async function updateBranch(agent: Agent, drift: BaseDrift): Promise<void> {
  const ask = async () => {
    await api.sendPrompt(agent.id, updateBranchPrompt(agent, drift));
    toast.success("Asked the agent to update its branch", {
      description: drift.conflicts?.length ? `And to resolve ${pluralize(drift.conflicts.length, "conflict")}.` : undefined,
    });
  };
  try {
    if (drift.conflicts?.length || BUSY.has(agent.status)) return await ask();
    const merged = await api.updateFromBase(agent.id);
    if (merged === null) return await ask();
    toast.success(merged);
  } catch (e) {
    toast.error("Couldn't update the branch", { description: errorMessage(e) });
  } finally {
    void refreshDrift(agent.id, true);
  }
}

/**
 * Says the agent's base branch has moved on since it started (and whether merging would conflict),
 * with "Update branch". Shows only once a diff or PR refresh has looked; nothing when up to date.
 */
export function DriftChip({
  agent,
  compact = false,
  tile = false,
  className,
}: {
  agent: Agent;
  /** Icon and count only. */
  compact?: boolean;
  /** Small, for a Mission card's footer: "main +3". */
  tile?: boolean;
  className?: string;
}) {
  const drift = useDrift((s) => s.byAgent[agent.id]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  if (!drift || drift.behind === 0) return null;
  const conflicts = drift.conflicts?.length ?? 0;
  const label = `${driftLabel(drift)}${conflicts ? " · may conflict" : ""}`;
  const run = async () => {
    setBusy(true);
    await updateBranch(agent, drift);
    setBusy(false);
    setOpen(false);
  };
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={label}
          title={tile ? label : undefined}
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => e.stopPropagation()}
          className={cn(
            "inline-flex max-w-full shrink-0 items-center gap-1.5 rounded-full border transition-colors",
            tile ? "h-5 px-1.5 text-micro" : "h-7 px-2 text-xs",
            conflicts
              ? "border-warn/35 bg-warn/10 text-warn hover:bg-warn/15"
              : "border-line bg-card/60 text-muted hover:border-line-strong hover:text-fg",
            className,
          )}
        >
          {conflicts ? <TriangleAlert className="h-3 w-3 shrink-0" /> : <GitBranch className="h-3 w-3 shrink-0" />}
          {tile ? (
            <span className="truncate font-mono">
              {drift.base} +{drift.behind}
            </span>
          ) : (
            <>
              <span className={cn("truncate", compact && "sr-only")}>{label}</span>
              {compact && <span className="tabular">{drift.behind}</span>}
            </>
          )}
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80">
        {/* Portaled, but React events still bubble to a clickable Mission card. */}
        <div onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
          <p className="text-small font-medium text-fg">{driftLabel(drift)} since this agent started</p>
          <p className="mt-1 text-meta text-muted">
            {conflicts
              ? `Merging it now would conflict in ${pluralize(conflicts, "file")}. Update branch asks the agent to merge and resolve them.`
              : drift.conflicts
                ? "It merges cleanly. Update branch brings those commits into the agent's branch."
                : "Update branch brings those commits into the agent's branch."}
          </p>
          {conflicts > 0 && (
            <ul className="mt-2 space-y-0.5 font-mono text-meta text-fg/90">
              {drift.conflicts!.slice(0, 6).map((f) => (
                <li key={f} className="truncate" title={f}>
                  {f}
                </li>
              ))}
              {conflicts > 6 && <li className="text-steel">and {conflicts - 6} more</li>}
            </ul>
          )}
          <div className="mt-3 flex justify-end">
            <Button size="sm" variant="primary" disabled={busy} onClick={() => void run()}>
              {busy ? <Spinner className="h-3.5 w-3.5 text-current" /> : <GitMerge className="!h-3.5 !w-3.5" />}
              Update branch
            </Button>
          </div>
        </div>
      </PopoverContent>
    </Popover>
  );
}
