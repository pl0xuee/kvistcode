// Where `open_path` sends a link or a path when the desktop UI runs in a browser: web links to a
// new tab, a file or folder on the server to the Files tab of the agent working there.

/** An agent's working folder, for finding which one a path belongs to. */
export interface AgentPlace {
  id: string;
  cwd: string;
}

function trimSlash(p: string): string {
  return p.length > 1 ? p.replace(/[\\/]+$/, "") : p;
}

/**
 * The agent whose folder holds `path`, and the path inside it ("" for the folder itself):
 * `preferred` (the agent on screen) first, else the agent with the deepest folder. Null when no
 * agent works there, or the path climbs out with "..".
 */
export function workspaceTarget(
  path: string,
  agents: AgentPlace[],
  preferred: string | null,
): { agentId: string; rel: string } | null {
  const p = trimSlash(path.trim());
  if (!p || /(^|[\\/])\.\.([\\/]|$)/.test(p)) return null;
  let best: { agentId: string; rel: string; rank: number } | null = null;
  for (const a of agents) {
    const root = trimSlash(a.cwd.trim());
    if (!root) continue;
    let rel: string | null = null;
    if (p === root) rel = "";
    else if (root === "/" && p.startsWith("/")) rel = p.slice(1);
    else if (p.startsWith(root) && /[\\/]/.test(p[root.length] ?? "")) rel = p.slice(root.length + 1).replace(/\\/g, "/");
    if (rel === null) continue;
    const rank = root.length + (a.id === preferred ? 1e6 : 0);
    if (!best || rank > best.rank) best = { agentId: a.id, rel, rank };
  }
  return best && { agentId: best.agentId, rel: best.rel };
}

/** A web link `open_path` may open in a new tab (http, https, mailto), else null. */
export function webLink(target: string): string | null {
  const t = target.trim();
  if (/^https?:\/\//i.test(t)) {
    try {
      return new URL(t).href;
    } catch {
      return null;
    }
  }
  if (/^mailto:/i.test(t)) return safeMailto(t);
  return null;
}

/** A `mailto:` link without its `attach`-style extras: only to, subject, body, cc and bcc survive. */
export function safeMailto(href: string): string | null {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (url.protocol !== "mailto:") return null;
  const keep = new URLSearchParams();
  for (const [k, v] of url.searchParams) {
    if (["to", "cc", "bcc", "subject", "body"].includes(k.toLowerCase())) keep.append(k, v);
  }
  const q = keep.toString();
  return `mailto:${url.pathname}${q ? `?${q}` : ""}`;
}

/** Any other URL scheme (file:, javascript:, vscode:...): refused, as in the desktop app. */
export function isOtherUrl(target: string): boolean {
  const m = /^([a-z][a-z0-9+.-]+):/i.exec(target.trim());
  // One letter is a Windows drive ("C:\x"), not a scheme.
  return !!m && m[1].length > 1;
}
