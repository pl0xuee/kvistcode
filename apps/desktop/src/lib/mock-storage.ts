// The browser mock's Settings → Storage: made-up sizes for the seeded agents' worktrees.
import type { Agent, CleanResult, LeftoverWorktree, StorageReport } from "./types";

const GB = 1e9;
const cleaned = new Set<string>();
// Agents' temp files: what running agents use, and what the rest left behind.
const TEMP_IN_USE = 0.04 * GB;
let tempLeft = 0.23 * GB;
let leftovers: LeftoverWorktree[] = [
  { path: "/home/sam/.local/share/dev.armada.app/worktrees/old-spike-3f2a", bytes: 2.4 * GB, hasChanges: false },
  { path: "/home/sam/.local/share/dev.armada.app/worktrees/try-vite-7c1d", bytes: 0.6 * GB, hasChanges: true },
];

function sizes(a: Agent, i: number) {
  const build = cleaned.has(a.id) ? 0 : ((i * 37) % 11) * 0.45 * GB;
  return { bytes: build + 0.08 * GB + (i % 3) * 0.05 * GB, buildBytes: build };
}

export function mockStorageReport(agents: Agent[]): StorageReport {
  const list = agents
    .filter((a) => a.worktree)
    .map((a, i) => ({
      agentId: a.id,
      title: a.title,
      project: a.projectPath.split(/[\\/]/).filter(Boolean).pop() ?? a.projectPath,
      path: a.cwd,
      ...sizes(a, i + 1),
      archived: a.archived,
      busy: a.status === "working",
      lastActivityAt: a.lastActivityAt,
    }));
  return {
    disk: { free: 41 * GB, total: 230 * GB },
    diskLow: false,
    dataDir: "/home/sam/.local/share/dev.armada.app",
    data: [
      { label: "Database", bytes: 0.31 * GB },
      { label: "Tools", bytes: 0.84 * GB },
      { label: "Voice models", bytes: 0.47 * GB },
      { label: "Pictures", bytes: 0.02 * GB },
      { label: "Logs", bytes: 0.01 * GB },
      { label: "Temp files", bytes: TEMP_IN_USE + tempLeft },
    ],
    tempBytes: TEMP_IN_USE + tempLeft,
    agents: list,
    leftovers: [...leftovers],
  };
}

export function mockCleanBuildFiles(agents: Agent[], ids?: string[]): CleanResult {
  const report = mockStorageReport(agents);
  const r: CleanResult = { freedBytes: 0, cleaned: 0, skippedBusy: 0 };
  for (const a of report.agents) {
    if (ids && !ids.includes(a.agentId)) continue;
    if (a.busy) {
      r.skippedBusy++;
      continue;
    }
    if (a.buildBytes > 0) {
      r.freedBytes += a.buildBytes;
      r.cleaned++;
      cleaned.add(a.agentId);
    }
  }
  return r;
}

export function mockClearTempFiles(agents: Agent[]): CleanResult {
  const r: CleanResult = {
    freedBytes: tempLeft,
    cleaned: tempLeft > 0 ? 3 : 0,
    skippedBusy: agents.filter((a) => a.running).length,
  };
  tempLeft = 0;
  return r;
}

export function mockRemoveLeftover(path: string): number {
  const hit = leftovers.find((l) => l.path === path);
  if (!hit) throw new Error("That folder isn't a leftover worktree");
  leftovers = leftovers.filter((l) => l !== hit);
  return hit.bytes;
}
