/** The folder picker on "New agent": recent folders, breadcrumbs, and listing or creating folders on the server. */
import { api, type FolderListing } from "./api";
import { activeBackend, handleAuthError } from "./controller";
import type { Agent } from "./types";

/** How many recent folders are offered under the folder field. */
export const RECENT_FOLDERS = 6;

/** Without a trailing separator, except a root (`/`, `C:\`). */
export function trimSlash(p: string): string {
  const s = p.trim();
  if (/^([A-Za-z]:)?[\\/]+$/.test(s)) return s.replace(/[\\/]+$/, "") + (s.includes("\\") ? "\\" : "/");
  return s.replace(/[\\/]+$/, "");
}

/** The folders agents worked in, most recent first, each once. */
export function recentFolders(agents: Agent[], max = RECENT_FOLDERS): string[] {
  const out: string[] = [];
  const sorted = [...agents].sort((a, b) => (b.lastActivityAt || b.createdAt || 0) - (a.lastActivityAt || a.createdAt || 0));
  for (const a of sorted) {
    const p = a.projectPath ? trimSlash(a.projectPath) : "";
    if (!p || out.includes(p)) continue;
    out.push(p);
    if (out.length >= max) break;
  }
  return out;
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
  return kept.map((c, i) => ({ name: i === 0 && at >= 0 ? "Home" : (c.split(/[\\/]+/).filter(Boolean).pop() ?? c), path: c }));
}

/** The folders in `path` (the home folder when omitted). Throws on failure; the picker shows it. */
export async function listFolder(path?: string, hidden = false): Promise<FolderListing> {
  const b = activeBackend();
  if (!b) throw new Error("Not connected");
  try {
    return await api.folders(b, path, hidden);
  } catch (e) {
    handleAuthError(e);
    throw e;
  }
}

/** Creates a folder on the server. Throws on failure. */
export async function createFolder(path: string): Promise<FolderListing> {
  const b = activeBackend();
  if (!b) throw new Error("Not connected");
  try {
    return await api.createFolder(b, path);
  } catch (e) {
    handleAuthError(e);
    throw e;
  }
}
