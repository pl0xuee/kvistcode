import { CircleAlert, CircleCheck, Download, ExternalLink, Loader2, RefreshCw, Undo2 } from "lucide-react";
import { useState } from "react";
import { CopyButton } from "@/components/CopyButton";
import { ProviderGlyph } from "@/components/ProviderGlyph";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/misc";
import { startInstall, startToolUpdate } from "@/lib/actions";
import { PROVIDERS } from "@/lib/providers";
import { canInstall, canRollBack, toolStatus, versionParts, type ToolStatus } from "@/lib/toolVersions";
import type { ProviderInfo } from "@/lib/types";
import { cn } from "@/lib/utils";

export function providerReady(p: ProviderInfo) {
  return p.installed && (!p.adapterRequired || p.adapterInstalled);
}

export function anyMissing(providers: ProviderInfo[]) {
  return providers.some((p) => !providerReady(p));
}

/** One provider's CLI: its status, versions and the one thing to do about it (install or update). */
export function ProviderCard({ info, className }: { info: ProviderInfo; className?: string }) {
  const meta = PROVIDERS[info.provider];
  const ready = providerReady(info);
  const status = toolStatus(info);
  const versions = versionParts(info);
  const rollBack = canRollBack(info);
  const [confirmRollback, setConfirmRollback] = useState(false);
  return (
    <div
      className={cn(
        "relative overflow-hidden rounded-xl border bg-card edge transition-colors",
        status.kind === "missing" || status.kind === "update" ? "border-warn/25" : "border-line",
        className,
      )}
    >
      <div className="relative flex flex-wrap items-start gap-x-3.5 gap-y-3 p-4">
        <ProviderGlyph provider={info.provider} size="lg" />
        <div className="min-w-0 flex-1 basis-[240px]">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[14px] font-semibold tracking-tight">{info.displayName}</span>
            <span className="text-caption text-steel">
              {meta.tagline} · {meta.vendor}
            </span>
            <StatusChip status={status} />
          </div>
          {versions.length > 0 && (
            <p className="selectable mt-1.5 text-caption text-muted tabular">{versions.join(" · ")}</p>
          )}
          {status.kind === "setup" && (
            <p className="mt-1 text-caption text-muted">Using the system install until Kvistcode's own copy is ready.</p>
          )}
          {info.path && <p className="selectable mt-1.5 truncate font-mono text-meta text-steel">{info.path}</p>}
          {!ready && (
            <>
              <div className="mt-3 flex items-center gap-1 rounded-lg border border-line bg-code py-1 pl-3 pr-1">
                <code className="selectable min-w-0 flex-1 truncate font-mono text-meta text-muted">
                  {info.installCommand}
                </code>
                <CopyButton text={info.installCommand} />
              </div>
              {!info.nodeAvailable && (
                <p className="mt-1.5 text-caption text-steel">Kvistcode downloads Node.js for it if needed.</p>
              )}
            </>
          )}
        </div>
        <div className="flex shrink-0 flex-col items-end gap-1.5">
          {info.managed && info.updateAvailable ? (
            <Button size="sm" variant="primary" onClick={() => void startToolUpdate(info.provider)}>
              <Download /> Update{info.latestVersion ? ` to ${info.latestVersion}` : ""}
            </Button>
          ) : (
            canInstall(info) && (
              <Button size="sm" variant="secondary" onClick={() => void startInstall(info.provider)}>
                <Download /> Install
              </Button>
            )
          )}
          {rollBack && (
            <Button size="sm" variant="ghost" onClick={() => setConfirmRollback(true)}>
              <Undo2 /> Roll back to {info.testedVersion}
            </Button>
          )}
          <a
            href={info.docsUrl}
            rel="noreferrer noopener"
            className="inline-flex h-6 items-center gap-1 rounded-md px-2.5 text-meta text-steel transition-colors hover:text-fg"
          >
            Docs <ExternalLink className="h-3 w-3" />
          </a>
        </div>
      </div>
      {rollBack && (
        <ConfirmDialog
          open={confirmRollback}
          onOpenChange={setConfirmRollback}
          title={`Roll back ${meta.short} to ${info.testedVersion}?`}
          description={`This installs ${info.testedVersion}, the version this Kvistcode was tested with, in place of ${info.managedVersion}. Automatic updates may move it forward again when a newer release is found.`}
          confirmLabel="Roll back"
          onConfirm={() => {
            setConfirmRollback(false);
            void startToolUpdate(info.provider, true);
          }}
        />
      )}
    </div>
  );
}

function StatusChip({ status }: { status: ToolStatus }) {
  switch (status.kind) {
    case "uptodate":
      return (
        <Badge tone="ok">
          <CircleCheck /> {status.label}
        </Badge>
      );
    case "update":
      return (
        <Badge tone="warn">
          <RefreshCw /> {status.label}
        </Badge>
      );
    case "setup":
      return (
        <Badge>
          <Loader2 className="animate-spin" /> {status.label}
        </Badge>
      );
    case "missing":
      return (
        <Badge tone="warn">
          <CircleAlert /> {status.label}
        </Badge>
      );
  }
}
