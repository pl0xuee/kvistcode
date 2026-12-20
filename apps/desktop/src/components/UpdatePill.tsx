import { ArrowDownToLine, CircleArrowUp, ExternalLink, FileText, X } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { attempt } from "@/lib/actions";
import { useGuardedInstall } from "./settings/useGuardedInstall";
import { api } from "@/lib/api";
import { capability } from "@/lib/capabilities";
import { isServerHost } from "@/lib/host";
import { useServerUpdate } from "@/lib/server/browser/updates";
import { cn } from "@/lib/utils";
import { useApp } from "@/store/app";
import { Button } from "./ui/button";
import { Dialog, DialogBody, DialogContent, DialogFooter } from "./ui/dialog";
import { Popover, PopoverContent, PopoverTrigger } from "./ui/popover";
import { Tooltip } from "./ui/tooltip";

const Markdown = lazy(() => import("./Markdown").then((m) => ({ default: m.Markdown })));

/** Title-bar pill announcing an app update, with install progress. */
export function UpdatePill({ compact = false }: { compact?: boolean }) {
  const update = useApp((s) => s.update);
  const dismissed = useApp((s) => s.updateDismissed);
  const progress = useApp((s) => s.updateProgress);
  const [notesOpen, setNotesOpen] = useState(false);
  const [open, setOpen] = useState(false);
  const guarded = useGuardedInstall();
  const server = useServerUpdate();

  if (!update || (dismissed && !progress) || !capability("updater").available) return null;

  const installing = progress !== null;
  const ratio = progress?.total ? Math.min(1, progress.downloaded / progress.total) : null;
  // The server installed it and restarts once its agents finish: say so, and offer to restart now.
  const waitingOn = installing && isServerHost() && server?.phase === "waiting" ? server.waitingOn : 0;

  const tip = waitingOn
    ? "Update waiting"
    : installing
    ? ratio !== null
      ? `Updating ${Math.round(ratio * 100)}%`
      : "Updating…"
    : `Update ${update.version}`;

  return (
    <>
      {guarded.dialog}
      <Popover open={open} onOpenChange={setOpen}>
        <Tooltip content={tip} side="bottom" disabled={!compact}>
          <PopoverTrigger asChild>
            <button
              type="button"
              // The accessible name starts with the visible text (WCAG 2.5.3).
              aria-label={
                installing
                  ? tip
                  : `Update ${update.version}: Kvistcode ${update.version} is available`
              }
              className={cn(
                "relative flex h-[24px] shrink-0 items-center justify-center gap-1.5 overflow-hidden whitespace-nowrap rounded-full border border-accent/40 bg-accent/10 text-meta font-medium text-accent transition-colors hover:bg-accent/15",
                compact ? "w-[26px] px-0" : "pl-2 pr-2.5",
              )}
            >
              {installing ? (
                <>
                  <span
                    className="absolute inset-y-0 left-0 origin-left bg-accent/20 transition-transform duration-200"
                    style={{ width: "100%", transform: `scaleX(${ratio ?? 0.15})` }}
                    aria-hidden
                  />
                  <ArrowDownToLine className="relative h-3.5 w-3.5 animate-breathe" />
                  {!compact && (
                    <span className="relative tabular">
                      {waitingOn
                        ? "Update waiting"
                        : ratio !== null
                          ? `Updating ${Math.round(ratio * 100)}%`
                          : "Updating…"}
                    </span>
                  )}
                </>
              ) : (
                <>
                  <CircleArrowUp className="h-3.5 w-3.5" />
                  {!compact && <span>Update {update.version}</span>}
                </>
              )}
            </button>
          </PopoverTrigger>
        </Tooltip>
        <PopoverContent align="end" className="w-80 p-0">
          <div className="flex items-start gap-3 p-3.5">
            <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-accent/30 bg-accent/10 text-accent">
              <CircleArrowUp className="h-4 w-4" />
            </span>
            <div className="min-w-0 flex-1">
              <div className="text-body font-semibold">Kvistcode {update.version} is available</div>
              <div className="text-caption text-muted">
                You have {update.currentVersion}
                {update.date ? ` · released ${new Date(update.date).toLocaleDateString()}` : ""}
              </div>
            </div>
            {!installing && (
              <button
                type="button"
                aria-label="Dismiss update"
                onClick={() => {
                  useApp.setState({ updateDismissed: true });
                  setOpen(false);
                }}
                className="rounded-md p-1 text-steel hover:bg-gunmetal hover:text-fg"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
          {installing && (
            <div className="px-3.5 pb-3">
              <div className="h-1.5 overflow-hidden rounded-full bg-base">
                <div
                  className={
                    ratio === null
                      ? "shimmer-bar h-full w-full"
                      : "h-full origin-left rounded-full bg-accent transition-transform duration-200"
                  }
                  style={ratio === null ? undefined : { transform: `scaleX(${ratio})` }}
                />
              </div>
              <p className="mt-1.5 text-meta text-steel">
                {waitingOn
                  ? `${server?.installed ?? "The update"} is installed. The server restarts when ${waitingOn === 1 ? "1 agent finishes" : `${waitingOn} agents finish`}.`
                  : isServerHost()
                  ? "The server restarts into the update. This page reloads by itself."
                  : "Kvistcode restarts automatically when the update is installed."}
              </p>
            </div>
          )}
          <div className="flex items-center gap-2 border-t border-line px-3.5 py-2.5">
            {update.notes && (
              <Button size="sm" variant="ghost" onClick={() => setNotesOpen(true)}>
                <FileText /> Release notes
              </Button>
            )}
            <div className="ml-auto" />
            {update.canInstall ? (
              <Button size="sm" variant="primary" disabled={installing && !waitingOn} onClick={guarded.request}>
                <ArrowDownToLine /> {waitingOn ? "Restart now" : "Install & restart"}
              </Button>
            ) : (
              <Button
                size="sm"
                variant="primary"
                onClick={() => void attempt("Couldn't open the release page", () => api.openPath(update.url))}
              >
                <ExternalLink /> Download
              </Button>
            )}
          </div>
        </PopoverContent>
      </Popover>

      <Dialog open={notesOpen} onOpenChange={setNotesOpen}>
        <DialogContent
          title={`What's new in ${update.version}`}
          description={
            update.date ? `Released ${new Date(update.date).toLocaleDateString()}` : `Version ${update.version}`
          }
        >
          <DialogBody>
            <Suspense fallback={null}>
              <Markdown text={update.notes ?? "No release notes."} />
            </Suspense>
          </DialogBody>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => void attempt("Couldn't open the release page", () => api.openPath(update.url))}
            >
              <ExternalLink /> View on GitHub
            </Button>
            {update.canInstall && (
              <Button
                variant="primary"
                disabled={installing}
                onClick={() => {
                  setNotesOpen(false);
                  guarded.request();
                }}
              >
                <ArrowDownToLine /> Install & restart
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
