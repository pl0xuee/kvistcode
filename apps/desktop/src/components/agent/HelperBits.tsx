import { AlertTriangle, Check, Clock, GitFork, RefreshCw } from "lucide-react";
import { attempt } from "@/lib/actions";
import { api } from "@/lib/api";
import { relativeTimeLong } from "@/lib/format";
import { syncPresentation, type SyncTone } from "@/lib/helpers";
import type { Agent } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useIdentity } from "@/hooks/useIdentity";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { Button } from "../ui/button";
import { Spinner } from "../ui/misc";
import { Popover, PopoverContent, PopoverTrigger } from "../ui/popover";

const TONE: Record<SyncTone, string> = {
  ok: "border-ok/30 bg-ok/10 text-ok",
  busy: "border-accent/30 bg-accent/10 text-accent",
  wait: "border-line-strong bg-card/60 text-muted",
  warn: "border-warn/40 bg-warn/12 text-warn",
};

/** Main agent of a helper plus its short provider name; null for plain agents. */
function useMain(agent: Agent): { main: Agent; name: string } | null {
  const main = useApp((s) => (agent.parentId ? s.agents[agent.parentId] : undefined));
  const identity = useIdentity(main?.provider ?? agent.provider, main?.customAgentId ?? null);
  return main ? { main, name: identity.short } : null;
}

async function syncNow(agent: Agent) {
  const updated = await attempt("Couldn't sync the helper", () => api.syncHelper(agent.id));
  if (updated) useApp.getState().upsertAgent(updated);
}

async function askMain(agent: Agent) {
  await attempt("Couldn't ask the main agent to merge", () => api.askMainToMerge(agent.id));
}

/** "Helper of <main>" line under a helper's title; opens the main agent. */
export function HelperOfLine({ agent }: { agent: Agent }) {
  const ctx = useMain(agent);
  if (!ctx) return null;
  return (
    <button
      type="button"
      onClick={() => useUi.getState().openAgent(ctx.main.id)}
      className="flex min-w-0 shrink items-center gap-1.5 text-left text-meta leading-none text-steel transition-colors hover:text-fg"
    >
      <GitFork className="h-3 w-3 shrink-0 text-accent" />
      <span className="shrink-0">Helper of</span>
      <span className="min-w-0 truncate text-muted">{ctx.main.title}</span>
    </button>
  );
}

/** The agent a forked agent came from (the details card's "Forked from" row); opens it while it is still there. */
export function ForkedFromLink({ agent }: { agent: Agent }) {
  const src = useApp((s) => (agent.forkedFrom ? s.agents[agent.forkedFrom] : undefined));
  if (!agent.forkedFrom) return null;
  if (!src) return <span className="text-steel">A deleted agent</span>;
  return (
    <button
      type="button"
      onClick={() => useUi.getState().openAgent(src.id)}
      className="min-w-0 truncate text-left text-muted transition-colors hover:text-fg"
    >
      {src.title}
    </button>
  );
}

/** Sync state of a helper with its main agent; the popover holds the actions. */
export function SyncChip({ agent }: { agent: Agent }) {
  const ctx = useMain(agent);
  if (!ctx || !agent.helperSync) return null;
  const sync = agent.helperSync;
  const view = syncPresentation(sync, ctx.name);
  const merging = sync.state === "merging";
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={`Sync status: ${view.label}`}
          className={cn(
            "inline-flex h-5 max-w-[220px] shrink-0 items-center gap-1 rounded-full border px-1.5 text-micro font-medium transition-[filter] hover:brightness-125",
            TONE[view.tone],
          )}
        >
          {merging ? (
            <Spinner className="h-3 w-3 shrink-0" />
          ) : sync.state === "inSync" ? (
            <Check className="h-3 w-3 shrink-0" strokeWidth={2.75} />
          ) : sync.state === "conflict" ? (
            <AlertTriangle className="h-3 w-3 shrink-0" />
          ) : (
            <Clock className="h-3 w-3 shrink-0" />
          )}
          <span className="truncate">{view.label}</span>
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80">
        <div className="flex items-center gap-2 text-body font-semibold">{view.label}</div>
        <p className="mt-1 text-caption leading-relaxed text-muted">
          {sync.state === "inSync" &&
            `This helper and ${ctx.name} have each other's changes${sync.files > 0 ? ` (${sync.files} file${sync.files === 1 ? "" : "s"} merged)` : ""}.`}
          {sync.state === "pendingToMain" &&
            `The helper's changes are merged into ${ctx.name}'s files when ${ctx.name} finishes its turn.`}
          {sync.state === "pendingFromMain" && `${ctx.name}'s latest changes are being copied into this helper.`}
          {sync.state === "merging" && "Merging changes both ways…"}
          {sync.state === "conflict" && (sync.detail ?? "Both agents changed the same lines.")}
        </p>
        {sync.lastSyncAt && (
          <p className="mt-1.5 text-meta text-steel">Last synced {relativeTimeLong(sync.lastSyncAt)}</p>
        )}
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="xs" variant="secondary" disabled={merging} onClick={() => void syncNow(agent)}>
            {/* The conflict banner's name for the same action. */}
            <RefreshCw className="!h-3 !w-3" /> {sync.state === "conflict" ? "Retry merge" : "Sync now"}
          </Button>
          {sync.state === "conflict" && (
            <Button size="xs" variant="primary" onClick={() => void askMain(agent)}>
              Ask the main agent to merge
            </Button>
          )}
        </div>
      </PopoverContent>
    </Popover>
  );
}

/**
 * Shown while a helper's merge is stuck (`embedded`: a row of the pinned dock, no banner chrome).
 * In a narrow tile the buttons take their own line under the message.
 */
export function ConflictBanner({ agent, embedded = false }: { agent: Agent; embedded?: boolean }) {
  const ctx = useMain(agent);
  if (!ctx || agent.helperSync?.state !== "conflict") return null;
  return (
    <div
      role="status"
      className={cn(
        "@container/conflict shrink-0 px-4 py-2 text-caption",
        !embedded && "border-b border-warn/25 bg-warn/[0.07]",
      )}
    >
      <div className="flex items-center gap-x-2.5 gap-y-1.5 @max-[420px]/conflict:flex-wrap">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-warn" />
        <span className="min-w-0 flex-1 truncate text-fg" title={agent.helperSync.detail ?? undefined}>
          <span className="font-medium">Merge conflict</span>
          {agent.helperSync.detail && <span className="text-muted"> · {agent.helperSync.detail}</span>}
        </span>
        <div className="flex shrink-0 items-center gap-2 @max-[420px]/conflict:w-full @max-[420px]/conflict:justify-end">
          <Button size="xs" variant="secondary" onClick={() => void syncNow(agent)}>
            Retry merge
          </Button>
          <Button size="xs" variant="primary" onClick={() => void askMain(agent)}>
            Ask the main agent to merge
          </Button>
        </div>
      </div>
    </div>
  );
}
