// Settings → Storage: wording and ordering for the storage report.
import { formatBytes, pluralize } from "./format";
import type { AgentStorage, CleanResult, DiskSpace } from "./types";

/** "41 GB free of 230 GB (82% used)". */
export function diskLine(disk: DiskSpace): string {
  const used = disk.total > 0 ? Math.round(((disk.total - disk.free) / disk.total) * 100) : 0;
  return `${formatBytes(disk.free)} free of ${formatBytes(disk.total)} (${used}% used)`;
}

/** Percent of the disk in use, 0-100. */
export function diskUsedPercent(disk: DiskSpace): number {
  if (disk.total <= 0) return 0;
  return Math.min(100, Math.max(0, ((disk.total - disk.free) / disk.total) * 100));
}

/** Most build output first, then the biggest folders. */
export function sortAgents(agents: AgentStorage[]): AgentStorage[] {
  return [...agents].sort((a, b) => b.buildBytes - a.buildBytes || b.bytes - a.bytes);
}

/** Build output that "Clean all idle" would remove now. */
export function idleBuildBytes(agents: AgentStorage[]): number {
  return agents.reduce((sum, a) => sum + (a.busy ? 0 : a.buildBytes), 0);
}

/** "41.2 GB in 18 worktrees. 31.9 GB of it is build files in idle ones." */
export function worktreesLine(agents: AgentStorage[]): string {
  if (agents.length === 0) return "No agent has its own worktree.";
  const total = agents.reduce((sum, a) => sum + a.bytes, 0);
  const idle = idleBuildBytes(agents);
  const head = `${formatBytes(total)} in ${pluralize(agents.length, "worktree")}.`;
  return idle > 0 ? `${head} ${formatBytes(idle)} of it is build files in idle ones.` : head;
}

/** What a clean did, for its toast. */
export function cleanSummary(r: CleanResult): string {
  const busy = r.skippedBusy > 0 ? ` ${pluralize(r.skippedBusy, "busy agent")} left alone.` : "";
  if (r.cleaned === 0) return `Nothing to remove.${busy}`;
  return `Freed ${formatBytes(r.freedBytes)} from ${pluralize(r.cleaned, "worktree")}.${busy}`;
}

/** What "Clear temp files" did, for its toast. */
export function tempSummary(r: CleanResult): string {
  const busy = r.skippedBusy > 0 ? ` ${pluralize(r.skippedBusy, "running agent")} left alone.` : "";
  if (r.freedBytes === 0) return `Nothing to remove.${busy}`;
  return `Freed ${formatBytes(r.freedBytes)}.${busy}`;
}
