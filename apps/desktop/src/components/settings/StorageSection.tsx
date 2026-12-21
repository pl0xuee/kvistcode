import { AlertTriangle, Eraser, FolderX, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { api } from "@/lib/api";
import { commandState, fullAccessState } from "@/lib/capabilities";
import { formatBytes, relativeTimeLong } from "@/lib/format";
import { cleanSummary, diskLine, diskUsedPercent, idleBuildBytes, sortAgents, tempSummary, worktreesLine } from "@/lib/storage";
import type { LeftoverWorktree, Settings, StorageReport, StorageSettings } from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Input } from "@/components/ui/input";
import { Spinner } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import { NeedsCommand, NeedsFullAccess, NeedsFullAccessNote } from "@/components/ui/Unavailable";
import { ProviderGlyph } from "@/components/ProviderGlyph";
import { useApp } from "@/store/app";
import { LearnMore } from "./Disclosure";
import { SectionHeader, SettingGroup, SettingRow } from "./SettingRow";
import { saveSettingsPatch } from "./settingsErrors";
import { useCommitOnUnmount } from "./useCommitOnUnmount";

function save(storage: StorageSettings) {
  return saveSettingsPatch({ storage }, (message) => toast.error("Couldn't save settings", { description: message }));
}

/** Settings → Storage: what agents' worktrees take, cleaning them up, and the low-disk warning. */
export function StorageSection({ settings }: { settings: Settings }) {
  // A browser paired with phone access on kvistcode-server can't read the report (it names the
  // server's folders): say so instead of showing it as a failure.
  const reportState = commandState("storage_report");
  const [report, setReport] = useState<StorageReport | null>(null);
  const [loading, setLoading] = useState(reportState.available);
  const [error, setError] = useState<string | null>(null);
  const [cleaning, setCleaning] = useState<string | null>(null);
  const [removing, setRemoving] = useState<LeftoverWorktree | null>(null);
  const [removeBusy, setRemoveBusy] = useState(false);
  // Only the latest measurement counts: one started before a clean must not put the old sizes back.
  const latest = useRef(0);

  const load = useCallback(async () => {
    const n = ++latest.current;
    setLoading(true);
    try {
      const r = await api.storageReport();
      if (n !== latest.current) return;
      setReport(r);
      setError(null);
    } catch (e) {
      if (n === latest.current) setError(errorMessage(e));
    } finally {
      if (n === latest.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (reportState.available) void load();
  }, [load, reportState.available]);

  const clean = async (key: string, ids?: string[]) => {
    setCleaning(key);
    try {
      const r = await api.cleanBuildFiles(ids);
      toast.success("Build files removed", { description: cleanSummary(r) });
      await load();
    } catch (e) {
      toast.error("Couldn't remove build files", { description: errorMessage(e) });
    } finally {
      setCleaning(null);
    }
  };

  const clearTemp = async () => {
    setCleaning("temp");
    try {
      const r = await api.clearTempFiles();
      toast.success("Temp files removed", { description: tempSummary(r) });
      await load();
    } catch (e) {
      toast.error("Couldn't remove temp files", { description: errorMessage(e) });
    } finally {
      setCleaning(null);
    }
  };

  const removeLeftover = async () => {
    if (!removing) return;
    setRemoveBusy(true);
    try {
      const freed = await api.removeLeftoverWorktree(removing.path);
      toast.success("Folder removed", { description: `Freed ${formatBytes(freed)}.` });
      setRemoving(null);
      await load();
    } catch (e) {
      toast.error("Couldn't remove the folder", { description: errorMessage(e) });
    } finally {
      setRemoveBusy(false);
    }
  };

  const agents = report ? sortAgents(report.agents) : [];
  const idleBytes = report ? idleBuildBytes(report.agents) : 0;

  return (
    <div className="space-y-8">
      <SectionHeader
        title="Storage"
        description={
          <>
            Disk used by agents&rsquo; worktrees and their build folders.
            <LearnMore>
              Agents in their own worktree build their own copy of the project. Build folders (target, node_modules,
              dist, .venv and the like) are removed here; your code, commits and uncommitted changes stay. On Linux,
              agents keep their temp files in Kvistcode&rsquo;s data folder instead of /tmp; ones unused for a day are
              removed.
            </LearnMore>
          </>
        }
        right={
          <NeedsCommand command="storage_report">
            <Button size="sm" variant="secondary" onClick={() => void load()} disabled={loading}>
              {loading ? <Spinner className="h-3.5 w-3.5" /> : <RefreshCw />}
              Refresh
            </Button>
          </NeedsCommand>
        }
      />

      <NeedsFullAccessNote what="storage settings or seeing what takes space" className="mb-0" />
      {!reportState.available && fullAccessState().available && (
        <p role="note" className="rounded-lg border border-line bg-raised/40 px-3 py-2 text-caption text-muted">
          What takes space can't be shown here. {reportState.reason}
        </p>
      )}

      {error && (
        <p role="alert" className="rounded-lg border border-err/30 bg-err/[0.06] px-3 py-2 text-caption text-err">
          Couldn't measure storage: {error}
        </p>
      )}

      {!report && loading && !error && (
        <p role="status" className="flex items-center gap-2 text-caption text-muted">
          <Spinner className="h-3.5 w-3.5" /> Measuring folders. With many worktrees this can take a moment.
        </p>
      )}

      {report && (
        <SettingGroup
          title="Disk"
          right={
            <NeedsCommand command="clear_temp_files">
              <Button
                size="sm"
                variant="secondary"
                disabled={cleaning !== null || report.tempBytes === 0}
                title={
                  report.tempBytes === 0
                    ? "No temp files"
                    : "Remove agents' temp files. Agents that are running keep theirs."
                }
                onClick={() => void clearTemp()}
              >
                {cleaning === "temp" ? <Spinner className="h-3.5 w-3.5" /> : <Eraser />}
                Clear temp files
              </Button>
            </NeedsCommand>
          }
        >
          <div className="space-y-2 px-4 py-3.5">
            {report.disk ? (
              <>
                <div className="flex flex-wrap items-center justify-between gap-2 text-body">
                  <span className={cn("font-medium", report.diskLow ? "text-err" : "text-fg")}>
                    {diskLine(report.disk)}
                  </span>
                  {report.diskLow && (
                    <span className="inline-flex items-center gap-1 text-caption text-err">
                      <AlertTriangle className="h-3.5 w-3.5" /> Almost full
                    </span>
                  )}
                </div>
                <div
                  className="h-1.5 overflow-hidden rounded-full bg-raised"
                  role="meter"
                  aria-label="Disk used"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round(diskUsedPercent(report.disk))}
                >
                  <div
                    className={cn("h-full origin-left rounded-full", report.diskLow ? "bg-err" : "bg-accent")}
                    style={{ transform: `scaleX(${diskUsedPercent(report.disk) / 100})` }}
                  />
                </div>
              </>
            ) : (
              <p className="text-body text-muted">Couldn't read how much room the disk has left.</p>
            )}
            <p className="break-all text-caption text-muted">
              Kvistcode's data: <span className="font-mono">{report.dataDir}</span>
            </p>
          </div>
          {report.data.length > 0 && (
            <div className="flex flex-wrap gap-x-5 gap-y-1 px-4 py-3 text-caption text-muted">
              {report.data.map((p) => (
                <span key={p.label}>
                  {p.label} <span className="tabular-nums text-fg">{formatBytes(p.bytes)}</span>
                </span>
              ))}
            </div>
          )}
        </SettingGroup>
      )}

      <AutoClean settings={settings.storage} />

      {report && (
        <SettingGroup
          title="Agent worktrees"
          description={worktreesLine(agents)}
          right={
            agents.length > 0 && (
              <NeedsCommand command="clean_build_files">
                <Button
                  size="sm"
                  disabled={cleaning !== null || idleBytes === 0}
                  title={idleBytes === 0 ? "No build files to remove" : "Remove build files from every idle worktree"}
                  onClick={() => void clean("all")}
                >
                  {cleaning === "all" ? <Spinner className="h-3.5 w-3.5" /> : <Eraser />}
                  Clean all idle
                </Button>
              </NeedsCommand>
            )
          }
        >
          {agents.length === 0 ? (
            <p className="px-4 py-3.5 text-caption text-muted">Nothing here yet.</p>
          ) : (
            agents.map((a) => (
              <div key={a.agentId} className="flex flex-wrap items-center gap-x-4 gap-y-1.5 px-4 py-3">
                <div className="min-w-0 flex-1 basis-[220px]">
                  <p className="flex min-w-0 items-center gap-1.5 text-body font-medium text-fg" title={a.path}>
                    <AgentGlyph agentId={a.agentId} />
                    <span className="truncate">{a.title}</span>
                  </p>
                  <p className="truncate text-caption text-muted">
                    {a.project}
                    {a.archived && " · archived"}
                    {a.busy && " · in use"}
                    {a.lastActivityAt > 0 && ` · last active ${relativeTimeLong(a.lastActivityAt)}`}
                  </p>
                </div>
                <div className="text-right text-caption tabular-nums text-muted">
                  <span className="text-fg">{formatBytes(a.bytes)}</span>
                  {a.buildBytes > 0 && <span> · build {formatBytes(a.buildBytes)}</span>}
                </div>
                <NeedsCommand command="clean_build_files">
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={a.busy || a.buildBytes === 0 || cleaning !== null}
                    title={
                      a.busy
                        ? "In use (the agent is working, or a dev server or terminal command runs there): its build files are left alone"
                        : a.buildBytes === 0
                          ? "No build files"
                          : "Remove this worktree's build files"
                    }
                    onClick={() => void clean(a.agentId, [a.agentId])}
                  >
                    {cleaning === a.agentId ? <Spinner className="h-3.5 w-3.5" /> : <Eraser />}
                    {a.busy ? "Busy" : "Clean"}
                  </Button>
                </NeedsCommand>
              </div>
            ))
          )}
        </SettingGroup>
      )}

      {report && report.leftovers.length > 0 && (
        <SettingGroup
          title="Leftover folders"
          description="Worktree folders no agent uses any more. Removing one deletes the folder; its git branch is kept."
        >
          {report.leftovers.map((l) => (
            <div key={l.path} className="flex flex-wrap items-center gap-x-4 gap-y-1.5 px-4 py-3">
              <div className="min-w-0 flex-1 basis-[220px]">
                <p className="truncate font-mono text-small text-fg" title={l.path}>
                  {l.path.split(/[\\/]/).pop()}
                </p>
                {l.hasChanges && (
                  <p className="inline-flex items-center gap-1 text-caption text-warn">
                    <AlertTriangle className="h-3.5 w-3.5" /> Has changes that were never committed
                  </p>
                )}
              </div>
              <span className="text-caption tabular-nums text-fg">{formatBytes(l.bytes)}</span>
              <NeedsCommand command="remove_leftover_worktree">
                <Button size="sm" variant="secondary" onClick={() => setRemoving(l)}>
                  <FolderX />
                  Remove
                </Button>
              </NeedsCommand>
            </div>
          ))}
        </SettingGroup>
      )}

      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && !removeBusy && setRemoving(null)}
        title="Remove this folder?"
        description={
          removing?.hasChanges
            ? "It has changes that were never committed. They will be lost."
            : `Deletes ${formatBytes(removing?.bytes ?? 0)}. The git branch is kept.`
        }
        confirmLabel="Remove"
        danger
        busy={removeBusy}
        onConfirm={removeLeftover}
      >
        {removing && <p className="break-all font-mono text-caption text-muted">{removing.path}</p>}
      </ConfirmDialog>
    </div>
  );
}

function AutoClean({ settings }: { settings: StorageSettings }) {
  const [days, setDays] = useState(String(settings.cleanAfterDays));
  useEffect(() => setDays(String(settings.cleanAfterDays)), [settings.cleanAfterDays]);
  const parsed = Number(days);
  const valid = Number.isInteger(parsed) && parsed >= 1 && parsed <= 365;

  const commitDays = () => {
    if (!valid) {
      setDays(String(settings.cleanAfterDays));
      return;
    }
    if (parsed !== settings.cleanAfterDays) void save({ ...settings, cleanAfterDays: parsed });
  };
  useCommitOnUnmount(commitDays);

  return (
    <SettingGroup title="Automatic clean-up">
      <SettingRow
        title="Remove build files from idle worktrees"
        description="When an agent is archived, and once its worktree has been idle this long. Agents that are working are never touched."
        htmlFor="storage-auto-clean"
      >
        <NeedsFullAccess>
          <Switch
            id="storage-auto-clean"
            checked={settings.autoClean}
            onCheckedChange={(autoClean) => void save({ ...settings, autoClean })}
          />
        </NeedsFullAccess>
      </SettingRow>
      <SettingRow title="Idle for" description="Days without activity, 1 to 365." htmlFor="storage-days">
        <NeedsFullAccess>
          <div className="flex items-center gap-2">
            <Input
              id="storage-days"
              inputMode="numeric"
              value={days}
              disabled={!settings.autoClean}
              onChange={(e) => setDays(e.target.value.replace(/[^0-9]/g, ""))}
              onBlur={commitDays}
              onKeyDown={(e) => e.key === "Enter" && (e.currentTarget as HTMLInputElement).blur()}
              aria-invalid={!valid}
              className={cn("w-20 text-right tabular-nums", !valid && "border-err/60")}
            />
            <span className="text-caption text-muted">days</span>
          </div>
        </NeedsFullAccess>
      </SettingRow>
      <SettingRow
        title="Warn when the disk is almost full"
        description="A notification (and phone push, if set up) when less than 10% or 10 GB is left."
        htmlFor="storage-low-disk"
      >
        <NeedsFullAccess>
          <Switch
            id="storage-low-disk"
            checked={settings.lowDiskWarning}
            onCheckedChange={(lowDiskWarning) => void save({ ...settings, lowDiskWarning })}
          />
        </NeedsFullAccess>
      </SettingRow>
    </SettingGroup>
  );
}

/** Which provider a worktree's agent runs: agents compared side by side share a title. */
function AgentGlyph({ agentId }: { agentId: string }) {
  const provider = useApp((s) => s.agents[agentId]?.provider);
  const customAgentId = useApp((s) => s.agents[agentId]?.customAgentId);
  if (!provider) return null;
  return <ProviderGlyph provider={provider} customAgentId={customAgentId} size="xs" />;
}
