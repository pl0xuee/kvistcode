import {
  AlertCircle,
  ArrowUp,
  Check,
  ChevronRight,
  Clock,
  Folder,
  FolderGit2,
  FolderPlus,
  Home,
  RefreshCw,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { createRoot, type Root } from "react-dom/client";
import { useApp } from "@/store/app";
import {
  baseName,
  createDir,
  crumbs,
  folderNameProblem,
  joinPath,
  listDirs,
  pickedFolders,
  recentFolders,
  rememberPicked,
  trimSlash,
  type FolderListing,
} from "@/lib/server/folders";
import { cn, errorMessage, prettyPath } from "@/lib/utils";
import { Button } from "../ui/button";
import { Dialog, DialogContent, DialogFooter } from "../ui/dialog";
import { Input } from "../ui/input";
import { Spinner } from "../ui/misc";
import { Switch } from "../ui/switch";

/**
 * "Choose a folder" for the UI served by kvistcode-server: the folders on the server, where the
 * desktop app opens the system's folder dialog. Starts at `start` when it exists, else at the
 * server user's home folder. Folders only, never files.
 */
export function FolderBrowser({
  open,
  start,
  onPick,
  onCancel,
}: {
  open: boolean;
  start?: string;
  onPick: (path: string) => void;
  onCancel: () => void;
}) {
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onCancel()}>
      <DialogContent
        title="Choose a folder"
        description="Folders on the computer running Kvistcode."
        className="w-[min(760px,calc(100vw-32px))]"
        sheet
      >
        {open && <Body start={start} onPick={onPick} />}
      </DialogContent>
    </Dialog>
  );
}

function Body({ start, onPick }: { start?: string; onPick: (path: string) => void }) {
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [typed, setTyped] = useState<string | null>(null);
  const [naming, setNaming] = useState<string | null>(null);
  const [nameError, setNameError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  // Only the newest request may show its answer.
  const seq = useRef(0);
  const listRef = useRef<HTMLUListElement>(null);

  const recentProjects = useApp((s) => s.settings?.recentProjects);
  const agentsById = useApp((s) => s.agents);
  const recent = useMemo(
    () => recentFolders(pickedFolders(), recentProjects ?? [], Object.values(agentsById)),
    [recentProjects, agentsById],
  );

  const load = async (path: string | undefined, showHidden = hidden, fallBackHome = false) => {
    const n = ++seq.current;
    setLoading(true);
    setError(null);
    try {
      let next = await listDirs(path, showHidden);
      if (fallBackHome && path && !next.exists) next = await listDirs(undefined, showHidden);
      if (n !== seq.current) return;
      setListing(next);
      setTyped(null);
      setNaming(null);
    } catch (e) {
      if (n !== seq.current) return;
      if (fallBackHome && path) return void load(undefined, showHidden);
      setError(errorMessage(e));
    } finally {
      if (n === seq.current) setLoading(false);
    }
  };

  useEffect(() => {
    void load(start?.trim() || undefined, false, true);
    // Only when it opens: `start` is the field as it was then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const here = listing?.exists ? listing : null;
  const trail = here ? crumbs(here.path, here.home) : [];
  const atHome = !!here && !!here.home && trimSlash(here.path) === trimSlash(here.home);

  const pick = (path: string) => {
    rememberPicked(path);
    onPick(trimSlash(path));
  };

  const go = (e: FormEvent) => {
    e.preventDefault();
    const p = typed?.trim();
    if (p) void load(p);
  };

  const create = async (e: FormEvent) => {
    e.preventDefault();
    if (!listing || naming === null || creating) return;
    const problem = folderNameProblem(naming);
    if (problem) return setNameError(problem);
    setCreating(true);
    setNameError(null);
    try {
      const made = await createDir(joinPath(listing.path, naming.trim()));
      ++seq.current;
      setListing(made);
      setNaming(null);
      setError(null);
    } catch (err) {
      setNameError(errorMessage(err));
    } finally {
      setCreating(false);
    }
  };

  const createMissing = async () => {
    if (!listing || creating) return;
    setCreating(true);
    try {
      const made = await createDir(listing.path);
      ++seq.current;
      setListing(made);
      setError(null);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setCreating(false);
    }
  };

  // Arrow keys move between folders; Backspace goes up (outside the text fields).
  const onListKey = (e: React.KeyboardEvent) => {
    const rows = [...(listRef.current?.querySelectorAll<HTMLButtonElement>("button[data-row]") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = e.key === "ArrowDown" ? Math.min(rows.length - 1, at + 1) : Math.max(0, at - 1);
      rows[next]?.focus();
    } else if (e.key === "Backspace" && here?.parent) {
      e.preventDefault();
      void load(here.parent);
    }
  };

  return (
    <>
      <div className="flex min-h-0 flex-1 border-t border-line">
        {/* Places: home and the folders used lately. */}
        <nav aria-label="Places" className="w-[200px] shrink-0 overflow-y-auto border-r border-line bg-panel/40 p-2 max-sm:hidden">
          <PlaceButton
            icon={<Home />}
            label="Home"
            title={listing?.home ?? "Home"}
            active={atHome}
            onClick={() => void load(undefined)}
          />
          {recent.length > 0 && (
            <>
              <p className="mb-1 mt-3 flex items-center gap-1.5 px-2 text-micro font-medium uppercase tracking-wide text-steel">
                <Clock className="h-3 w-3" />
                Recent
              </p>
              {recent.map((p) => (
                <PlaceButton
                  key={p}
                  icon={<Folder />}
                  label={baseName(p)}
                  title={p}
                  active={!!here && trimSlash(here.path) === p}
                  onClick={() => void load(p)}
                />
              ))}
            </>
          )}
        </nav>

        <div className="flex min-w-0 flex-1 flex-col">
          {/* Up, the path as breadcrumbs (click to type one), new folder. */}
          <div className="flex shrink-0 items-center gap-1.5 px-3 py-2">
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label="Up one folder"
              title="Up one folder"
              disabled={!here?.parent || loading}
              onClick={() => here?.parent && void load(here.parent)}
            >
              <ArrowUp />
            </Button>
            {typed !== null ? (
              <form onSubmit={go} className="min-w-0 flex-1">
                <Input
                  autoFocus
                  aria-label="Folder path"
                  value={typed}
                  onChange={(e) => setTyped(e.target.value)}
                  onBlur={() => !typed.trim() && setTyped(null)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      setTyped(null);
                    }
                  }}
                  placeholder="/full/path/to/folder"
                  className="h-7 font-mono text-small"
                />
              </form>
            ) : (
              <nav
                aria-label="Folder path"
                className="min-w-0 flex-1 cursor-text overflow-x-auto rounded-md [scrollbar-width:none]"
                onClick={(e) => {
                  if (e.target === e.currentTarget && here) setTyped(here.path);
                }}
              >
                <ol className="flex w-max items-center gap-0.5 pr-6">
                  {trail.map((c, i) => {
                    const last = i === trail.length - 1;
                    return (
                      <li key={c.path} className="flex items-center gap-0.5">
                        {i > 0 && <ChevronRight className="h-3.5 w-3.5 shrink-0 text-steel" />}
                        <button
                          type="button"
                          disabled={loading}
                          aria-current={last ? "location" : undefined}
                          onClick={() => (last ? setTyped(c.path) : void load(c.path))}
                          title={last ? "Type a path" : c.path}
                          className={cn(
                            "h-7 max-w-[14rem] truncate rounded-md px-1.5 text-small transition-colors hover:bg-raised",
                            last ? "font-medium text-fg" : "text-muted hover:text-fg",
                          )}
                        >
                          {c.name}
                        </button>
                      </li>
                    );
                  })}
                </ol>
              </nav>
            )}
            <Button
              variant="ghost"
              size="sm"
              disabled={!here || loading || naming !== null}
              onClick={() => {
                setNaming("");
                setNameError(null);
              }}
            >
              <FolderPlus />
              New folder
            </Button>
          </div>

          <div className="min-h-[300px] flex-1 overflow-y-auto px-3 pb-2" aria-busy={loading}>
            {naming !== null && here && (
              <form onSubmit={(e) => void create(e)} className="mb-2 rounded-lg border border-line-strong bg-raised/40 p-2">
                <div className="flex items-center gap-2">
                  <FolderPlus className="h-4 w-4 shrink-0 text-steel" />
                  <Input
                    autoFocus
                    aria-label="New folder name"
                    value={naming}
                    onChange={(e) => {
                      setNaming(e.target.value);
                      setNameError(null);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Escape") {
                        e.preventDefault();
                        e.stopPropagation();
                        setNaming(null);
                      }
                    }}
                    placeholder="new-folder"
                    maxLength={255}
                    aria-invalid={!!nameError}
                    className="h-7 text-small"
                  />
                  <Button type="submit" size="sm" variant="primary" disabled={creating || !naming.trim()}>
                    {creating ? <Spinner className="text-current" /> : <Check />}
                    Create
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => setNaming(null)}>
                    Cancel
                  </Button>
                </div>
                {nameError && (
                  <p role="alert" className="mt-1.5 pl-6 text-caption text-err">
                    {nameError}
                  </p>
                )}
              </form>
            )}

            {error ? (
              <div role="alert" className="mt-1 rounded-lg border border-err/30 bg-err/[0.06] px-3 py-2.5 text-small text-fg">
                <p className="flex items-start gap-2">
                  <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-err" />
                  {error}
                </p>
                <div className="mt-2 flex gap-2 pl-6">
                  <Button size="sm" variant="secondary" onClick={() => void load(listing?.path)}>
                    <RefreshCw />
                    Try again
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => void load(undefined)}>
                    Go home
                  </Button>
                </div>
              </div>
            ) : !listing ? (
              <div className="flex h-40 items-center justify-center text-steel">
                <Spinner />
              </div>
            ) : !listing.exists ? (
              <div className="mt-1 rounded-lg border border-line bg-raised/30 px-4 py-5 text-center">
                <p className="text-body text-fg">This folder doesn't exist yet.</p>
                <p className="mt-0.5 truncate font-mono text-caption text-steel" title={listing.path}>
                  {listing.path}
                </p>
                <div className="mt-3 flex justify-center gap-2">
                  <Button size="sm" variant="secondary" disabled={creating} onClick={() => void createMissing()}>
                    {creating ? <Spinner className="text-current" /> : <FolderPlus />}
                    Create it
                  </Button>
                  {listing.parent && (
                    <Button size="sm" variant="ghost" onClick={() => void load(listing.parent ?? undefined)}>
                      Go up
                    </Button>
                  )}
                </div>
              </div>
            ) : listing.entries.length === 0 ? (
              <p className="mt-1 rounded-lg border border-dashed border-line px-4 py-8 text-center text-small text-muted">
                No folders in here.
              </p>
            ) : (
              <ul
                ref={listRef}
                aria-label={`Folders in ${baseName(listing.path)}`}
                onKeyDown={onListKey}
                className={cn("transition-opacity duration-150", loading && "opacity-60")}
              >
                {listing.entries.map((e) => (
                  <li key={e.path} className="group relative">
                    <button
                      type="button"
                      data-row
                      onClick={() => void load(e.path)}
                      title={e.path}
                      className="flex h-9 w-full items-center gap-2.5 rounded-md px-2 pr-24 text-left transition-colors hover:bg-raised focus-visible:bg-raised focus-visible:outline-hidden"
                    >
                      {e.isGitRepo ? (
                        <FolderGit2 className="h-4 w-4 shrink-0 text-accent" />
                      ) : (
                        <Folder className="h-4 w-4 shrink-0 text-steel" />
                      )}
                      <span className="min-w-0 flex-1 truncate text-body text-fg">{e.name}</span>
                      {e.isGitRepo && (
                        <span className="shrink-0 rounded border border-line px-1.5 text-micro text-muted">git</span>
                      )}
                    </button>
                    <Button
                      size="xs"
                      variant="secondary"
                      aria-label={`Choose ${e.name}`}
                      onClick={() => pick(e.path)}
                      className="absolute right-1.5 top-1/2 -translate-y-1/2 opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100"
                    >
                      Choose
                    </Button>
                  </li>
                ))}
              </ul>
            )}
            {here?.truncated && (
              <p className="mt-2 px-2 text-caption text-steel">Showing the first {here.entries.length} folders.</p>
            )}
          </div>
        </div>
      </div>

      <DialogFooter className="justify-between">
        <label className="flex cursor-pointer items-center gap-2 text-small text-muted">
          <Switch
            checked={hidden}
            onCheckedChange={(v) => {
              setHidden(v);
              if (listing) void load(listing.path, v);
            }}
            aria-label="Show hidden folders"
          />
          Show hidden folders
        </label>
        <div className="flex min-w-0 items-center gap-2">
          {here && (
            <span className="hidden min-w-0 max-w-[260px] truncate font-mono text-caption text-steel sm:inline" title={here.path}>
              {prettyPath(here.path)}
            </span>
          )}
          <Button variant="primary" disabled={!here || loading} onClick={() => here && pick(here.path)}>
            <Check />
            Use this folder
          </Button>
        </div>
      </DialogFooter>
    </>
  );
}

function PlaceButton({
  icon,
  label,
  title,
  active,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  title: string;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={title}
      aria-current={active ? "location" : undefined}
      className={cn(
        "flex h-8 w-full items-center gap-2 rounded-md px-2 text-left text-small transition-colors [&_svg]:h-4 [&_svg]:w-4 [&_svg]:shrink-0",
        active ? "bg-raised text-fg" : "text-muted hover:bg-raised hover:text-fg",
      )}
    >
      <span className={active ? "text-fg" : "text-steel"}>{icon}</span>
      <span className="min-w-0 truncate">{label}</span>
    </button>
  );
}

// ---- opened from anywhere (`pickFolder` in lib/window.ts) -----------------------------

let root: Root | null = null;
let pending: ((path: string | null) => void) | null = null;

/**
 * Opens the folder browser and resolves with the folder chosen, or null when cancelled. Rendered
 * in a root of its own, so every caller of `pickFolder` gets it without mounting anything.
 */
export function browseServerFolder(start?: string): Promise<string | null> {
  pending?.(null);
  if (!root) {
    const el = document.createElement("div");
    el.dataset.folderBrowser = "";
    document.body.appendChild(el);
    root = createRoot(el);
  }
  const r = root;
  const stamp = Date.now();
  return new Promise((resolve) => {
    const done = (path: string | null) => {
      if (pending !== done) return;
      pending = null;
      r.render(<FolderBrowser key={stamp} open={false} start={start} onPick={() => {}} onCancel={() => {}} />);
      resolve(path);
    };
    pending = done;
    r.render(<FolderBrowser key={stamp} open start={start} onPick={done} onCancel={() => done(null)} />);
  });
}
