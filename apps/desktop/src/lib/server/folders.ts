// The folder browser that stands in for the system folder dialog when the UI is served by
// kvistcode-server: folders on the server (never files), through the web-only commands
// `list_dirs` / `create_dir` (the same code as the phone app's /api/folders).

import { serverInvoke } from "./transport";

/** A folder on the server. */
export interface FolderEntry {
  name: string;
  path: string;
  isGitRepo?: boolean;
}

/** One folder and the folders in it, as `list_dirs` / `create_dir` answer. */
export interface FolderListing {
  /** Absolute; resolved when it exists. */
  path: string;
  /** null at the top (`/`). */
  parent: string | null;
  /** The server user's home folder. */
  home: string | null;
  /** false: nothing there yet (the browser offers to create it). */
  exists: boolean;
  entries: FolderEntry[];
  /** More folders than the server lists at once. */
  truncated?: boolean;
}

/** The folders in `path` on the server (its home folder when omitted). Rejects with a message. */
export function listDirs(path?: string, hidden = false): Promise<FolderListing> {
  return serverInvoke<FolderListing>("list_dirs", { path: path ?? null, hidden });
}

/** Creates `path` (and any missing parents) on the server and lists it. */
export function createDir(path: string): Promise<FolderListing> {
  return serverInvoke<FolderListing>("create_dir", { path });
}

/** Without a trailing separator, except a root (`/`, `C:\`). */
export function trimSlash(p: string): string {
  const s = p.trim();
  if (/^([A-Za-z]:)?[\\/]+$/.test(s)) return s.replace(/[\\/]+$/, "") + (s.includes("\\") ? "\\" : "/");
  return s.replace(/[\\/]+$/, "");
}

/** `dir` + `name` with the separator `dir` already uses. */
export function joinPath(dir: string, name: string): string {
  const sep = dir.includes("\\") && !dir.includes("/") ? "\\" : "/";
  const base = trimSlash(dir);
  return /[\\/]$/.test(base) ? base + name : `${base}${sep}${name}`;
}

/** The folder above `p`, or null at a root. */
export function parentPath(p: string): string | null {
  const s = trimSlash(p);
  if (/^([A-Za-z]:)?[\\/]$/.test(s)) return null;
  const i = Math.max(s.lastIndexOf("/"), s.lastIndexOf("\\"));
  if (i < 0) return null;
  const head = s.slice(0, i + 1);
  return /^([A-Za-z]:)?[\\/]$/.test(head) ? head : head.slice(0, -1);
}

export interface Crumb {
  name: string;
  path: string;
}

/** Breadcrumbs for `p`, from the root, or from "Home" when `p` is inside the home folder. */
export function crumbs(p: string, home: string | null = null): Crumb[] {
  const path = trimSlash(p);
  const chain: string[] = [];
  for (let cur: string | null = path; cur; cur = parentPath(cur)) chain.unshift(cur);
  const h = home ? trimSlash(home) : null;
  const at = h ? chain.indexOf(h) : -1;
  const kept = at >= 0 ? chain.slice(at) : chain;
  return kept.map((c, i) => ({
    name: i === 0 && at >= 0 ? "Home" : (c.split(/[\\/]+/).filter(Boolean).pop() ?? c),
    path: c,
  }));
}

/** A name the server can make a folder from: no separators, not `.` or `..`. */
export function folderNameProblem(name: string): string | null {
  const n = name.trim();
  if (!n) return "Type a name for the folder.";
  if (/[\\/]/.test(n)) return "A folder name can't contain / or \\.";
  if (n === "." || n === "..") return "Choose another name.";
  return null;
}

/** Where the folders picked in this browser are remembered (most recent first). */
export const PICKED_KEY = "kvistcode.pickedFolders";

/** How many recent folders the browser offers. */
export const RECENT_FOLDERS = 8;

export function pickedFolders(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(PICKED_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((p): p is string => typeof p === "string") : [];
  } catch {
    return [];
  }
}

/** Remembers a picked folder for next time. */
export function rememberPicked(path: string) {
  const p = trimSlash(path);
  try {
    localStorage.setItem(PICKED_KEY, JSON.stringify([p, ...pickedFolders().filter((x) => x !== p)].slice(0, 20)));
  } catch {
    // Not remembered: the recent projects still show.
  }
}

/**
 * The folders to offer under "Recent": the ones picked here, then the server's recent projects,
 * then the folders agents worked in (most recent first), each once.
 */
export function recentFolders(
  picked: string[],
  recentProjects: string[],
  agents: { projectPath: string; lastActivityAt?: number | null; createdAt?: number | null }[],
  max = RECENT_FOLDERS,
): string[] {
  const byActivity = [...agents]
    .sort((a, b) => (b.lastActivityAt || b.createdAt || 0) - (a.lastActivityAt || a.createdAt || 0))
    .map((a) => a.projectPath);
  const out: string[] = [];
  for (const raw of [...picked, ...recentProjects, ...byActivity]) {
    const p = raw ? trimSlash(raw) : "";
    if (!p || out.includes(p)) continue;
    out.push(p);
    if (out.length >= max) break;
  }
  return out;
}

/** The last part of a path, for a short label. */
export function baseName(p: string): string {
  const s = trimSlash(p);
  return s.split(/[\\/]+/).filter(Boolean).pop() ?? s;
}
