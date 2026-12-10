/** A small fake folder tree for the folder picker (GET/POST /api/folders), like the server's answers. */
import { ApiError, type FolderListing } from "@/lib/api";

/** POSIX only: the mock tree has no drive letters. */
const parentPath = (p: string): string | null => (p === "/" ? null : p.slice(0, p.lastIndexOf("/")) || "/");

export const MOCK_HOME = "/home/dev";

/** Folder → whether it is a git repository. */
const tree = new Map<string, boolean>([
  ["/", false],
  ["/home", false],
  ["/srv", false],
  ["/tmp", false],
  [MOCK_HOME, false],
  [`${MOCK_HOME}/.config`, false],
  [`${MOCK_HOME}/code`, false],
  [`${MOCK_HOME}/code/acme-web`, true],
  [`${MOCK_HOME}/code/acme-api`, true],
  [`${MOCK_HOME}/code/docs`, true],
  [`${MOCK_HOME}/code/research`, true],
  [`${MOCK_HOME}/code/infra`, true],
  [`${MOCK_HOME}/code/mobile-app`, true],
  [`${MOCK_HOME}/code/design-system`, true],
  [`${MOCK_HOME}/code/scratch`, false],
  [`${MOCK_HOME}/Documents`, false],
  [`${MOCK_HOME}/locked`, false],
]);

function resolve(raw: string | undefined): string {
  const p = (raw ?? "").trim();
  if (!p || p === "~") return MOCK_HOME;
  const full = p.startsWith("~/") ? `${MOCK_HOME}/${p.slice(2)}` : p;
  if (!full.startsWith("/")) throw new ApiError(400, "Enter the full path of a folder.");
  const parts: string[] = [];
  for (const part of full.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") parts.pop();
    else parts.push(part);
  }
  return `/${parts.join("/")}`;
}

function listing(path: string, hidden: boolean): FolderListing {
  if (!tree.has(path)) return { path, parent: parentPath(path), home: MOCK_HOME, exists: false, entries: [], truncated: false };
  if (path === `${MOCK_HOME}/locked`) throw new ApiError(403, "Kvistcode isn't allowed to open this folder.");
  const prefix = path === "/" ? "/" : `${path}/`;
  const entries = [...tree.entries()]
    .filter(([p]) => p !== path && p.startsWith(prefix) && !p.slice(prefix.length).includes("/"))
    .map(([p, git]) => ({ name: p.slice(prefix.length), path: p, isGitRepo: git }))
    .filter((e) => hidden || !e.name.startsWith("."))
    .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
  return { path, parent: parentPath(path), home: MOCK_HOME, exists: true, entries, truncated: false };
}

export function mockFolders(method: string, query: string, body: unknown): FolderListing {
  if (method === "POST") {
    const raw = (body as { path?: unknown } | null)?.path;
    if (typeof raw !== "string" || !raw.trim()) throw new ApiError(400, "Enter the full path of a folder.");
    const path = resolve(raw);
    for (let p: string | null = path; p && !tree.has(p); p = parentPath(p)) tree.set(p, false);
    return listing(path, false);
  }
  const q = new URLSearchParams(query);
  return listing(resolve(q.get("path") ?? undefined), q.get("hidden") === "1");
}
