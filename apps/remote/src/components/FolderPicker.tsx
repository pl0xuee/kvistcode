import { useEffect, useRef, useState } from "react";
import { errorMessage, type FolderListing } from "@/lib/api";
import { cn } from "@/lib/cn";
import { crumbs, listFolder } from "@/lib/folders";
import { looksLikePath } from "@/lib/newAgent";
import { hw } from "@/lib/host";
import { Icon, Spinner } from "./Icon";
import { Sheet } from "./Sheet";
import { Button } from "./ui";

/**
 * Browse the folders on the server and pick one. Starts at `start` when it is an existing
 * folder, else at the home folder. Lists folders only (never files).
 */
export function FolderPicker({ open, start, onClose, onPick }: { open: boolean; start: string; onClose: () => void; onPick: (path: string) => void }) {
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  // Only the newest request may show its answer.
  const seq = useRef(0);

  const load = async (path: string | undefined, showHidden = hidden, fallBackHome = false) => {
    const n = ++seq.current;
    setLoading(true);
    setError(null);
    try {
      let next = await listFolder(path, showHidden);
      if (fallBackHome && path && !next.exists) next = await listFolder(undefined, showHidden);
      if (n === seq.current) setListing(next);
    } catch (e) {
      if (n !== seq.current) return;
      if (fallBackHome && path) return void load(undefined, showHidden);
      setError(errorMessage(e));
    } finally {
      if (n === seq.current) setLoading(false);
    }
  };

  useEffect(() => {
    if (!open) return;
    setListing(null);
    void load(looksLikePath(start) ? start.trim() : undefined, hidden, true);
    // Only when it opens: `start` is the field as it was then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const here = listing?.exists ? listing : null;
  const trail = here ? crumbs(here.path, here.home) : [];

  return (
    <Sheet open={open} onClose={onClose} title="Choose a folder" description={hw("Folders on your computer.")}>
      <div className="flex items-center gap-1">
        <button
          type="button"
          aria-label="Up one folder"
          disabled={!here?.parent || loading}
          onClick={() => here?.parent && void load(here.parent)}
          className="press inline-flex h-11 w-11 shrink-0 items-center justify-center rounded-xl border border-line-strong bg-card text-fg disabled:opacity-40"
        >
          <Icon name="arrowUp" size={18} />
        </button>
        <nav aria-label="Folder path" className="scroll-x min-w-0 flex-1">
          <ol className="flex w-max items-center gap-0.5 pr-1">
            {trail.map((c, i) => {
              const last = i === trail.length - 1;
              return (
                <li key={c.path} className="flex items-center gap-0.5">
                  {i > 0 && <Icon name="chevronRight" size={14} className="shrink-0 text-steel" />}
                  <button
                    type="button"
                    disabled={last || loading}
                    aria-current={last ? "location" : undefined}
                    onClick={() => void load(c.path)}
                    title={c.path}
                    className={cn(
                      "press h-11 max-w-[12rem] truncate rounded-lg px-1.5 text-[14px]",
                      last ? "font-semibold text-fg" : "text-accent",
                    )}
                  >
                    {c.name}
                  </button>
                </li>
              );
            })}
          </ol>
        </nav>
      </div>

      <button
        type="button"
        role="switch"
        aria-checked={hidden}
        onClick={() => {
          setHidden(!hidden);
          if (here) void load(here.path, !hidden);
        }}
        className="press mt-1 flex h-11 items-center gap-2 px-1 text-[13.5px] text-muted"
      >
        <span className={cn("relative inline-flex h-[22px] w-[38px] shrink-0 rounded-full", hidden ? "bg-accent" : "bg-raised border border-line-strong")} aria-hidden>
          <span
            className="absolute top-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform duration-150"
            style={{ transform: `translateX(${hidden ? 17 : 2}px)` }}
          />
        </span>
        Show hidden folders
      </button>

      <div className="mt-1" aria-busy={loading}>
        {error ? (
          <div role="alert" className="rounded-2xl border border-err/30 bg-err/[0.06] px-3.5 py-3 text-[13.5px] leading-snug text-fg/90">
            <p className="flex items-start gap-2">
              <Icon name="alertCircle" size={16} className="mt-0.5 shrink-0 text-err" />
              {error}
            </p>
            <div className="mt-2 flex gap-2">
              <Button size="sm" variant="secondary" icon="refresh" onClick={() => void load(here?.path)}>
                Try again
              </Button>
              {here?.parent && (
                <Button size="sm" variant="ghost" onClick={() => void load(here.parent ?? undefined)}>
                  Go up
                </Button>
              )}
            </div>
          </div>
        ) : !listing ? (
          <div className="flex h-24 items-center justify-center text-steel">
            <Spinner size={20} />
          </div>
        ) : here && here.entries.length === 0 ? (
          <p className="rounded-2xl border border-line bg-card px-4 py-5 text-center text-[13.5px] text-muted">No folders in here.</p>
        ) : here ? (
          <ul className={cn("overflow-hidden rounded-2xl border border-line bg-card transition-opacity", loading && "opacity-60")}>
            {here.entries.map((e, i) => (
              <li key={e.path}>
                <button
                  type="button"
                  onClick={() => void load(e.path)}
                  className={cn("press-row flex min-h-12 w-full items-center gap-3 px-3.5 py-2 text-left", i > 0 && "border-t border-line/70")}
                >
                  <Icon name="folder" size={18} className="shrink-0 text-steel" />
                  <span className="min-w-0 flex-1 truncate text-[15px] text-fg">{e.name}</span>
                  {e.isGitRepo && (
                    <span className="inline-flex shrink-0 items-center gap-1 rounded-full border border-line-strong px-2 py-0.5 text-[11.5px] text-muted">
                      <Icon name="branch" size={12} />
                      git
                    </span>
                  )}
                  <Icon name="chevronRight" size={16} className="shrink-0 text-steel" />
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        {here?.truncated && <p className="mt-2 px-1 text-[12.5px] text-steel">Showing the first {here.entries.length} folders.</p>}
      </div>

      <div className="sticky bottom-0 -mx-5 mt-3 border-t border-line/70 bg-panel px-5 pt-3">
        {here && (
          <p className="mb-2 truncate font-mono text-[12px] text-steel" title={here.path}>
            {here.path}
          </p>
        )}
        <Button
          variant="primary"
          size="lg"
          icon="check"
          className="w-full"
          disabled={!here || loading}
          onClick={() => {
            if (!here) return;
            onPick(here.path);
            onClose();
          }}
        >
          Use this folder
        </Button>
      </div>
    </Sheet>
  );
}
