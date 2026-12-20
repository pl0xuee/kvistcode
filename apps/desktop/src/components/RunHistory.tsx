import { ArrowUpRight, ChevronDown, History } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { agentCostText, fullDate } from "@/lib/format";
import { formatDuration } from "@/lib/pr";
import { STATUS } from "@/lib/providers";
import { RUNS_SHOWN, runSeconds } from "@/lib/runs";
import type { Agent } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useApp } from "@/store/app";
import { StatusDot } from "./StatusDot";

/** The "Runs" disclosure on a schedule or trigger row, next to its other details. */
export function RunsToggle({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      aria-expanded={open}
      onClick={onToggle}
      className="-mx-1 flex items-center gap-1 rounded px-1 text-meta text-steel transition-colors hover:text-fg"
    >
      <History className="h-3.5 w-3.5" />
      Runs
      <ChevronDown className={cn("h-3 w-3 transition-transform", open && "rotate-180")} />
    </button>
  );
}

/**
 * The agents a schedule or trigger started, newest first: when, how it ended, how long it took and what
 * it cost. Mounted only while its disclosure is open, so closed rows don't watch every agent.
 */
export function RunHistory({
  select,
  onOpenAgent,
  empty = "Its agents have been deleted.",
}: {
  select: (agents: Record<string, Agent>) => Agent[];
  onOpenAgent: (id: string) => void;
  empty?: string;
}) {
  const runs = useApp(useShallow((s) => select(s.agents)));
  if (runs.length === 0) return <p className="px-2 py-1.5 text-caption text-steel">{empty}</p>;
  return (
    <>
      <ul aria-label="Runs" className="space-y-px">
        {runs.map((a) => {
          const secs = runSeconds(a);
          return (
            <li key={a.id}>
              <button
                type="button"
                onClick={() => onOpenAgent(a.id)}
                className="group/run grid w-full grid-cols-[auto_minmax(0,1fr)_auto_auto] items-center gap-x-3 rounded-md px-2 py-1.5 text-left text-caption transition-colors hover:bg-raised/60"
              >
                <StatusDot status={a.status} size={6} />
                <span className="flex min-w-0 items-center gap-2">
                  <span className="truncate text-fg/90 tabular">{fullDate(a.createdAt)}</span>
                  <span className="shrink-0 text-meta text-steel">
                    {STATUS[a.status].label}
                    {a.archived && " · archived"}
                  </span>
                  <ArrowUpRight className="h-3 w-3 shrink-0 text-steel opacity-0 transition-opacity group-hover/run:opacity-100" />
                </span>
                <span className="text-meta text-muted tabular">{secs === null ? "Running" : formatDuration(secs)}</span>
                <span className="w-14 text-right text-meta text-muted tabular">{agentCostText(a)}</span>
              </button>
            </li>
          );
        })}
      </ul>
      {runs.length === RUNS_SHOWN && (
        <p className="px-2 pt-1 text-meta text-steel">The last {RUNS_SHOWN} runs. Older ones are in the agent list.</p>
      )}
    </>
  );
}
