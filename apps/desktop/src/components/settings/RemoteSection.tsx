import {
  ExternalLink,
  Eye,
  EyeOff,
  Link2,
  Pencil,
  QrCode,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Smartphone,
  Trash2,
  Unplug,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { CopyButton } from "@/components/CopyButton";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { Select, type SelectOption } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Spinner } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import { Tooltip } from "@/components/ui/tooltip";
import { DesktopOnly, NeedsCommand } from "@/components/ui/Unavailable";
import { useNow } from "@/hooks/useNow";
import { useVisibleInterval } from "@/hooks/useVisibleInterval";
import { api } from "@/lib/api";
import { openExternal } from "@/lib/external";
import { isServerHost } from "@/lib/host";
import { reachCommands, type Reach } from "@/lib/server/reach";
import { PAIRING_ANCHOR } from "@/lib/settingsPages";
import { forgetThisBrowser, reloadPage, unpairAllAndPairAgain, type BrowserRemoteStatus } from "@/lib/server/repair";
import { relativeTimeLong } from "@/lib/format";
import type {
  LanAddress,
  RemoteDevice,
  RemoteSettings,
  RemoteStatus,
  Settings,
  ShareLink,
  TailscaleStatus,
} from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { useShallow } from "zustand/react/shallow";
import { useApp } from "@/store/app";
import { pollRemoteStatus } from "./remoteStatus";
import { FieldError } from "./FieldError";
import { fieldErrorId, saveSettingsPatch, useFieldError } from "./settingsErrors";
import { useCommitOnUnmount } from "./useCommitOnUnmount";
import { SectionHeader, SettingGroup, SettingRow } from "./SettingRow";
import { CertificateNote } from "@/components/server/CertificateNote";

/**
 * How remote access stays safe, one short point each (the options' own notes say the rest). On the
 * server, the reach row below says who can connect.
 */
const SECURITY_POINTS = [
  ...(isServerHost() ? [] : ["Off until you turn it on."]),
  "Tailscale is the safest way in: encrypted, and only your own devices can connect.",
  "On a local network, traffic is not encrypted. Use it only on Wi-Fi you trust.",
  "Pairing codes work once and expire in 5 minutes. You can remove any paired device below.",
  "Share links are read-only, for one agent, and expire.",
];

const REACH_HELP: Record<Reach, string> = {
  local: isServerHost()
    ? "A phone can't connect yet, so there is no pairing code."
    : "Only this computer can connect (localhost).",
  tailscale: "Your devices on Tailscale, from anywhere. Encrypted; nothing is opened on your network.",
  lan: "Phones and computers on this Wi-Fi. Not encrypted.",
};

const KIND_LABEL: Record<LanAddress["kind"], string> = {
  lan: "Wi-Fi / Ethernet",
  tailscale: "Tailscale",
  vpn: "VPN",
  virtual: "Virtual network",
};

const AUTO = "auto";

/** "Automatic" plus each address; a saved pick this computer no longer has stays listed. */
function networkOptions(addresses: LanAddress[], saved: string | null | undefined): SelectOption[] {
  const best = addresses[0];
  const options: SelectOption[] = [
    {
      value: AUTO,
      label: "Automatic",
      description: best ? `${KIND_LABEL[best.kind]} · ${best.ip}` : "Wi-Fi or Ethernet when connected",
    },
    ...addresses.map((a) => ({ value: a.ip, label: `${KIND_LABEL[a.kind]} · ${a.ip}`, description: a.interface })),
  ];
  if (saved && !addresses.some((a) => a.ip === saved)) {
    options.push({ value: saved, label: saved, description: "Not connected right now", disabled: true });
  }
  return options;
}

function validPort(raw: string): number | null {
  if (!/^\d+$/.test(raw.trim())) return null;
  const n = Number(raw.trim());
  return n >= 1024 && n <= 65535 ? n : null;
}

export function RemoteSection({ settings }: { settings: Settings }) {
  const remote = settings.remote;
  const [status, setStatus] = useState<RemoteStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [port, setPort] = useState(String(remote.port));
  const [confirmUnpair, setConfirmUnpair] = useState(false);
  const [rotating, setRotating] = useState(false);
  /** True while the server (re)starts after a change: show "Starting…", not a stale/error state. */
  const [starting, setStarting] = useState(false);
  const [confirmLan, setConfirmLan] = useState(false);
  const [showPairing, setShowPairing] = useState(false);

  // Follow the saved port, except while a rejected value is shown with its error (so it can be fixed).
  const keepTyped = useRef(false);
  useEffect(() => {
    if (keepTyped.current) return;
    setPort(String(remote.port));
  }, [remote.port]);

  const refresh = useCallback(async () => {
    try {
      setStatus(await api.remoteStatus());
      setLoadError(null);
    } catch (e) {
      setLoadError(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The pairing code is single use: keep the QR, the code's expiry and the device list current.
  const live = !!status?.running;
  useVisibleInterval(() => void refresh(), 5000, live);

  /** Persist remote settings (the backend starts/stops/restarts the server), then re-read status. */
  const apply = async (patch: Partial<RemoteSettings>) => {
    const current = useApp.getState().settings;
    if (!current) return;
    setApplying(true);
    // Validation errors (e.g. the port) land inline on their field; the store rolls back.
    keepTyped.current = "port" in patch;
    const ok = await saveSettingsPatch({ remote: { ...current.remote, ...patch } }, (message) =>
      toast.error("Couldn't update remote access", { description: message }),
    );
    // Release on the next tick, after the rollback re-render has been skipped.
    setTimeout(() => (keepTyped.current = !ok && "port" in patch), 0);
    if (!ok) {
      setApplying(false);
      return;
    }
    setStarting(true);
    try {
      await pollRemoteStatus((st, settled) => {
        setStatus(st);
        if (settled) setStarting(false);
      });
      setLoadError(null);
    } catch (e) {
      setLoadError(errorMessage(e));
      setStarting(false);
    }
    setApplying(false);
  };

  const reach: Reach = remote.tailscale ? "tailscale" : remote.lan ? "lan" : "local";

  const portBackendError = useFieldError("port");
  const parsedPort = validPort(port);
  const portError = parsedPort === null ? "Use a port between 1024 and 65535." : null;
  const commitPort = () => {
    if (parsedPort === null || parsedPort === remote.port) return;
    void apply({ port: parsedPort });
  };
  useCommitOnUnmount(commitPort);

  const unpair = async () => {
    setRotating(true);
    try {
      if (isServerHost()) {
        // This browser is signed out too: it pairs itself again with the code the server hands it.
        const done = await unpairAllAndPairAgain();
        if (done === "signed-out") toast.error("This browser was signed out too. Pair it again.");
        reloadPage();
        return;
      }
      setStatus(await api.remoteRotateToken());
      toast.success("All devices unpaired", { description: "Scan the pairing code to pair again." });
    } catch (e) {
      toast.error("Couldn't unpair devices", { description: errorMessage(e) });
    } finally {
      setRotating(false);
      setConfirmUnpair(false);
    }
  };

  return (
    <>
      <SectionHeader
        title="Phone & remote"
        description="Check on agents, approve requests and send prompts from your phone or another computer."
      />

      <div className="space-y-6">
        <div className="flex gap-3 rounded-xl border border-line bg-card/60 px-4 py-3 edge">
          <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
          <ul className="space-y-1 text-small leading-5 text-muted">
            {SECURITY_POINTS.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        </div>

        {isServerHost() ? (
          <ServerReach reach={reach} port={remote.port} https={!!status?.tlsFingerprint} />
        ) : (
          <SettingGroup>
            <SettingRow
              title="Remote access"
              description="Runs a small web server inside Kvistcode for the mobile companion and share links."
              htmlFor="remote-enabled"
            >
              {applying && (
                <span className="flex items-center gap-1.5 text-caption text-steel" role="status">
                  <Spinner className="h-3.5 w-3.5" /> Applying…
                </span>
              )}
              <DesktopOnly capability="remoteAccessSettings">
                <Switch
                  id="remote-enabled"
                  checked={remote.enabled}
                  disabled={applying}
                  onCheckedChange={(v) => void apply({ enabled: v })}
                />
              </DesktopOnly>
            </SettingRow>
            <SettingRow title="Reachable from" description={REACH_HELP[reach]}>
              <DesktopOnly capability="remoteAccessSettings">
                <Segmented<Reach>
                  aria-label="Reachable from"
                  value={reach}
                  onChange={(v) => {
                    if (v === reach) return;
                    // Opening the server to the network is a real exposure: confirm it.
                    if (v === "lan") setConfirmLan(true);
                    else void apply({ lan: false, tailscale: v === "tailscale" });
                  }}
                  options={[
                    { value: "local", label: "This computer", disabled: applying },
                    { value: "tailscale", label: "Tailscale", disabled: applying },
                    { value: "lan", label: "Local network", disabled: applying },
                  ]}
                />
              </DesktopOnly>
            </SettingRow>
            <SettingRow
              title="Port"
              description={portError ?? "Change it if something else on this computer already uses it."}
              htmlFor="remote-port"
            >
              <DesktopOnly capability="remoteAccessSettings">
                <div className="flex flex-col items-end">
                  <Input
                    id="remote-port"
                    inputMode="numeric"
                    value={port}
                    disabled={applying}
                    aria-invalid={!!portError || !!portBackendError}
                    aria-describedby={portBackendError ? fieldErrorId("port") : undefined}
                    onChange={(e) => setPort(e.target.value)}
                    onBlur={commitPort}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") commitPort();
                      if (e.key === "Escape") {
                        keepTyped.current = false;
                        setPort(String(remote.port));
                      }
                    }}
                    className={cn(
                      "h-8 w-[96px] text-right font-mono text-small tabular",
                      (portError || portBackendError) && "border-err/60 focus:border-err/70 focus:ring-err/15",
                    )}
                  />
                  <FieldError field="port" />
                </div>
              </DesktopOnly>
            </SettingRow>
            {remote.lan && status && (status.lanAddresses.length > 1 || remote.lanAddress) && (
              <SettingRow
                title="Network"
                description={networkDescription(status, remote.lanAddress)}
                htmlFor="remote-network"
              >
                <DesktopOnly capability="remoteAccessSettings">
                  <Select
                    id="remote-network"
                    aria-label="Network"
                    className="h-8 w-[240px]"
                    disabled={applying}
                    value={remote.lanAddress ?? AUTO}
                    onValueChange={(v) => void apply({ lanAddress: v === AUTO ? null : v })}
                    options={networkOptions(status.lanAddresses, remote.lanAddress)}
                  />
                </DesktopOnly>
              </SettingRow>
            )}
          </SettingGroup>
        )}

        {loadError ? (
          <div role="alert" className="flex items-center gap-3 rounded-xl border border-err/30 bg-err/[0.06] px-4 py-3">
            <p className="min-w-0 flex-1 text-small text-err">
              Couldn't read the remote server status: <span className="font-mono text-caption">{loadError}</span>
            </p>
            <Button size="sm" variant="secondary" onClick={() => void refresh()}>
              <RefreshCw /> Retry
            </Button>
          </div>
        ) : !status ? (
          <Skeleton className="h-[148px] rounded-xl" />
        ) : (
          <>
            <StatusCard status={status} starting={starting} />
            {/* On the server, the reach row above already says this (and how to change it). */}
            {status.running && reach === "local" && !isServerHost() && (
              <ReachNote
                kind="local"
                disabled={applying}
                onTailscale={() => void apply({ lan: false, tailscale: true })}
                onLan={() => setConfirmLan(true)}
              />
            )}
            {status.running && status.tlsFingerprint && <CertificateNote fingerprint={status.tlsFingerprint} />}
            {status.running && reach === "lan" && !status.tlsFingerprint && (
              <ReachNote
                kind="lan"
                disabled={applying}
                onTailscale={() => void apply({ lan: false, tailscale: true })}
              />
            )}
            {status.running && status.tailscale && (
              <TailscaleCard tailscale={status.tailscale} onRecheck={() => void refresh()} />
            )}
            {status.running && status.firewall && <FirewallCard firewall={status.firewall} />}
            {status.running && status.pairingUrl && reach !== "local" && (
              <PairingCard
                status={status}
                rotating={rotating}
                shown={showPairing}
                onShow={setShowPairing}
                onUnpair={() => setConfirmUnpair(true)}
              />
            )}
            <DevicesGroup
              devices={status.devices}
              currentDeviceId={(status as BrowserRemoteStatus).currentDeviceId ?? null}
              onChanged={(st) => setStatus(st)}
              onUnpairAll={() => setConfirmUnpair(true)}
              rotating={rotating}
            />
            <SharesGroup shares={status.shares} enabled={status.enabled} onChanged={() => void refresh()} />
          </>
        )}
      </div>

      <ConfirmDialog
        open={confirmLan}
        onOpenChange={setConfirmLan}
        title="Allow devices on your network?"
        description={
          <>
            Anyone on this network who scans the pairing code while it's shown can control your agents, and traffic on
            the local network isn't encrypted. Use it on networks you trust, not on public Wi-Fi; Tailscale is the safer
            choice. Kvistcode refuses to listen on a public address.
          </>
        }
        confirmLabel="Allow network access"
        onConfirm={() => {
          setConfirmLan(false);
          void apply({ lan: true, tailscale: false });
        }}
      />

      <ConfirmDialog
        open={confirmUnpair}
        onOpenChange={setConfirmUnpair}
        danger
        busy={rotating}
        title="Unpair all devices?"
        description={
          isServerHost()
            ? "Every paired phone and browser is signed out right away. This browser pairs itself again at once. Share links stay active."
            : "Every paired phone and browser is signed out right away. Share links stay active."
        }
        confirmLabel="Unpair all"
        onConfirm={unpair}
      />
    </>
  );
}

/** The address in use, warning when phones on the Wi-Fi can't reach it. */
function networkDescription(status: RemoteStatus, saved: string | null | undefined): string {
  const host = status.url ? new URL(status.url).hostname : null;
  const current = status.lanAddresses.find((a) => a.ip === host);
  if (current && (current.kind === "vpn" || current.kind === "virtual")) {
    return "Phones on your Wi-Fi can't reach this address. Pick Wi-Fi / Ethernet, or connect the phone to the same VPN.";
  }
  if (saved && !status.lanAddresses.some((a) => a.ip === saved)) {
    return "The address you picked isn't connected, so Kvistcode is using the best one available.";
  }
  return isServerHost()
    ? "Which of the server's addresses phones on your network connect to."
    : "Which of this computer's addresses phones on your network connect to.";
}

/**
 * What to do next for the two choices that need a word of advice: "This computer" can't pair
 * a phone, and the local network is plain HTTP.
 */
function ReachNote({
  kind,
  disabled,
  onTailscale,
  onLan,
}: {
  kind: "local" | "lan";
  disabled: boolean;
  onTailscale: () => void;
  onLan?: () => void;
}) {
  const local = kind === "local";
  return (
    <div
      role="note"
      // "Pair a phone…" lands here while there is no pairing code.
      data-settings-anchor={local ? PAIRING_ANCHOR : undefined}
      className="flex scroll-mt-6 gap-3 rounded-xl border border-warn/30 bg-warn/[0.06] px-4 py-3"
    >
      <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium">
          {local ? "A phone can't reach this yet" : "This connection is not encrypted"}
        </div>
        <p className="mt-0.5 text-small leading-relaxed text-muted">
          {local
            ? 'Right now only this computer can connect, so there is no pairing code. To use your phone, choose "Tailscale" (safest) or "Local network" above.'
            : "Anyone on the same Wi-Fi could read what your phone sends and receives. Use it only on a network you trust, or switch to Tailscale."}
        </p>
        {!isServerHost() && (
          <div className="mt-2.5 flex flex-wrap gap-2">
            <Button size="sm" variant="secondary" disabled={disabled} onClick={onTailscale}>
              Use Tailscale
            </Button>
            {local && onLan && (
              <Button size="sm" variant="ghost" disabled={disabled} onClick={onLan}>
                Use local network
              </Button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

/** Linux firewalls drop the phone's connections silently: Safari just shows a blank page. */
function FirewallCard({ firewall }: { firewall: NonNullable<RemoteStatus["firewall"]> }) {
  return (
    <div role="note" className="flex gap-3 rounded-xl border border-warn/30 bg-warn/[0.06] px-4 py-3">
      <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium">
          {isServerHost() ? "The server's firewall may block your phone" : "This computer's firewall may block your phone"}
        </div>
        <p className="mt-0.5 text-small leading-relaxed text-muted">
          {firewall.name} is on and doesn't allow Kvistcode's port, so a phone that scans the code waits on a blank
          page. Allow devices on your network by running this in a terminal:
        </p>
        <div className="mt-2 flex items-center gap-2">
          <code className="selectable min-w-0 flex-1 truncate rounded-lg border border-line bg-base/60 px-2.5 py-1.5 font-mono text-caption text-fg/90">
            {firewall.command}
          </code>
          <CopyButton text={firewall.command} />
        </div>
      </div>
    </div>
  );
}

function StatusCard({ status, starting }: { status: RemoteStatus; starting: boolean }) {
  if (!status.enabled) {
    return (
      <div className="flex items-center gap-3 rounded-xl border border-dashed border-line-strong bg-card/40 px-4 py-4">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-raised text-steel">
          <Smartphone className="h-4 w-4" />
        </span>
        <div className="min-w-0">
          <div className="text-body font-medium">Remote access is off</div>
          <div className="text-caption text-muted">Turn it on to pair your phone with a QR code.</div>
        </div>
      </div>
    );
  }
  if (status.error && !starting) {
    return (
      <div role="alert" className="flex items-start gap-3 rounded-xl border border-err/30 bg-err/[0.06] px-4 py-3.5">
        <Unplug className="mt-0.5 h-4 w-4 shrink-0 text-err" />
        <div className="min-w-0">
          <div className="text-body font-medium text-err">The remote server couldn't start</div>
          <p className="selectable mt-0.5 font-mono text-caption text-err/90">{status.error}</p>
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-xl border border-line bg-card px-4 py-3 edge">
      <span
        className={cn(
          "inline-flex h-6 items-center gap-1.5 rounded-full border px-2 text-meta font-medium",
          status.running ? "border-ok/30 bg-ok/10 text-ok" : "border-line-strong bg-raised text-muted",
        )}
      >
        {status.running ? (
          <span className="h-1.5 w-1.5 rounded-full bg-ok" />
        ) : (
          <Spinner className="h-3 w-3 text-current" />
        )}
        {status.running ? "Running" : "Starting…"}
      </span>
      {status.url && (
        <span className="selectable min-w-0 truncate font-mono text-caption text-fg/90">{status.url}</span>
      )}
      <span className="ml-auto text-caption text-steel">
        {status.lan || status.tailscale?.state === "on"
          ? lanLabel(status)
          : isServerHost()
            ? null
            : "This computer only"}
      </span>
    </div>
  );
}

/** Setup steps until Tailscale Serve is sharing Kvistcode, then what the phone needs. */
function TailscaleCard({ tailscale, onRecheck }: { tailscale: TailscaleStatus; onRecheck: () => void }) {
  if (tailscale.state === "on") {
    return (
      <div className="flex gap-3 rounded-xl border border-line bg-card/60 px-4 py-3 edge">
        <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-ok" />
        <p className="text-small leading-relaxed text-muted">
          Shared over Tailscale with HTTPS. Your phone needs the Tailscale app, signed in to the same account; then scan
          the pairing code below.
        </p>
      </div>
    );
  }
  if (tailscale.state === "checking") {
    return (
      <div role="status" className="flex items-center gap-2.5 rounded-xl border border-line bg-card/60 px-4 py-3 edge">
        <Spinner className="h-3.5 w-3.5 text-steel" />
        <span className="text-small text-muted">Setting up Tailscale…</span>
      </div>
    );
  }
  const title =
    tailscale.state === "notInstalled"
      ? "Install Tailscale"
      : tailscale.state === "notConnected"
        ? isServerHost()
          ? "Connect Tailscale on the server"
          : "Connect Tailscale on this computer"
        : tailscale.state === "needsOperator"
          ? "Let Kvistcode use Tailscale Serve"
          : tailscale.state === "needsHttps"
            ? "Turn on HTTPS for your tailnet"
            : "Tailscale couldn't share Kvistcode";
  return (
    <div role="note" className="flex gap-3 rounded-xl border border-warn/30 bg-warn/[0.06] px-4 py-3">
      <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium">{title}</div>
        {tailscale.message && (
          <p className="selectable mt-0.5 text-small leading-relaxed text-muted">{tailscale.message}</p>
        )}
        {tailscale.command && (
          <div className="mt-2 flex items-center gap-2">
            <code className="selectable min-w-0 flex-1 truncate rounded-lg border border-line bg-base/60 px-2.5 py-1.5 font-mono text-caption text-fg/90">
              {tailscale.command}
            </code>
            <CopyButton text={tailscale.command} />
          </div>
        )}
        <div className="mt-2.5 flex flex-wrap gap-2">
          {tailscale.link && (
            <Button size="sm" variant="secondary" onClick={() => void openExternal(tailscale.link as string)}>
              <ExternalLink /> {tailscale.state === "notInstalled" ? "Download Tailscale" : "Open"}
            </Button>
          )}
          <Button size="sm" variant="ghost" onClick={onRecheck}>
            <RefreshCw /> Check again
          </Button>
        </div>
      </div>
    </div>
  );
}

function lanLabel(status: RemoteStatus): string {
  if (status.tailscale?.state === "on") return "Tailscale";
  const host = status.url ? new URL(status.url).hostname : null;
  const current = status.lanAddresses.find((a) => a.ip === host);
  return current ? `${KIND_LABEL[current.kind]} (${current.interface})` : "LAN";
}

function PairingCard({
  status,
  rotating,
  shown,
  onShow,
  onUnpair,
}: {
  status: RemoteStatus;
  rotating: boolean;
  /** The QR and link let a device pair with full control: keep them hidden until asked for (screen sharing, shoulder surfing). */
  shown: boolean;
  onShow: (shown: boolean) => void;
  onUnpair: () => void;
}) {
  const url = status.pairingUrl ?? "";
  if (!shown) {
    return (
      <section
        aria-label="Pair a device"
        data-settings-anchor={PAIRING_ANCHOR}
        className="flex scroll-mt-6 flex-wrap items-center gap-3 rounded-xl border border-line bg-card px-4 py-3.5 edge"
      >
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-raised text-steel">
          <QrCode className="h-4 w-4" />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-body font-medium">Pair your phone</div>
          <div className="text-caption text-muted">
            The pairing code is hidden so it doesn't show up in screen shares. It works once and expires after 5
            minutes.
          </div>
        </div>
        <Button size="sm" variant="secondary" onClick={() => onShow(true)}>
          <Eye /> Show pairing code
        </Button>
        <NeedsCommand command="remote_rotate_token">
          <Button size="sm" variant="ghost" disabled={rotating} onClick={onUnpair}>
            {rotating ? <Spinner className="h-3.5 w-3.5" /> : <Unplug className="!h-3.5 !w-3.5" />}
            Unpair all
          </Button>
        </NeedsCommand>
      </section>
    );
  }
  return (
    <section
      aria-label="Pair a device"
      data-settings-anchor={PAIRING_ANCHOR}
      className="flex scroll-mt-6 flex-col gap-5 rounded-xl border border-line bg-card p-4 edge sm:flex-row sm:items-center"
    >
      <div className="flex shrink-0 justify-center">
        {status.qrSvg ? (
          <img
            src={`data:image/svg+xml;utf8,${encodeURIComponent(status.qrSvg)}`}
            alt="QR code for the pairing link"
            width={168}
            height={168}
            className="rounded-xl bg-white p-2.5 shadow-[0_8px_30px_-10px_rgba(0,0,0,0.6)]"
          />
        ) : (
          <div className="flex h-[168px] w-[168px] items-center justify-center rounded-xl border border-dashed border-line-strong text-caption text-steel">
            No QR code
          </div>
        )}
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <h3 className="text-[14px] font-semibold tracking-tight">Pair your phone</h3>
          <Button size="xs" variant="ghost" className="ml-auto" onClick={() => onShow(false)}>
            <EyeOff className="!h-3.5 !w-3.5" /> Hide
          </Button>
        </div>
        <ol className="mt-2 space-y-1 text-small text-muted">
          <li>
            <span className="mr-1.5 text-steel tabular">1.</span>Open the camera on your phone.
          </li>
          <li>
            <span className="mr-1.5 text-steel tabular">2.</span>Scan the code and open the link. It works once, for 5
            minutes.
          </li>
          <li>
            <span className="mr-1.5 text-steel tabular">3.</span>Add it to your home screen for one-tap access.
          </li>
        </ol>
        <div className="mt-3 flex min-w-0 items-center gap-1 rounded-lg border border-line bg-base/50 py-1 pl-2.5 pr-1">
          <span className="selectable min-w-0 flex-1 truncate font-mono text-meta text-fg/90" title={url}>
            {url}
          </span>
          <CopyButton text={url} label="Copy link" />
        </div>
        {!status.lan && !status.tailscale && (
          <p className="mt-2 text-caption text-steel">
            {isServerHost()
              ? "Only the computer running kvistcode-server can open it. Start it with --tailscale or --lan to pair a phone."
              : "Only this computer can open it. Turn on LAN access to pair a phone."}
          </p>
        )}
        <NeedsCommand command="remote_rotate_token">
          <Button size="sm" variant="danger" className="mt-3" disabled={rotating} onClick={onUnpair}>
            {rotating ? <Spinner className="h-3.5 w-3.5 text-current" /> : <Unplug className="!h-3.5 !w-3.5" />}
            Unpair all devices
          </Button>
        </NeedsCommand>
      </div>
    </section>
  );
}

function SharesGroup({ shares, enabled, onChanged }: { shares: ShareLink[]; enabled: boolean; onChanged: () => void }) {
  const now = useNow();
  // Titles of the shared agents only (not the whole agent map, which changes on every stream tick).
  const titles = useApp(useShallow((s) => shares.map((sh) => s.agents[sh.agentId]?.title ?? null)));
  const [revoking, setRevoking] = useState<string | null>(null);

  const revoke = async (link: ShareLink) => {
    setRevoking(link.id);
    try {
      await api.revokeShareLink(link.id);
      toast("Share link revoked", { description: link.agentTitle ?? undefined });
      onChanged();
    } catch (e) {
      toast.error("Couldn't revoke the link", { description: errorMessage(e) });
    } finally {
      setRevoking(null);
    }
  };

  return (
    <SettingGroup
      title="Share links"
      description="Read-only live views of a single agent: messages and a tool outline, no command output, files or local paths. Create one from an agent's menu: Share live view…"
    >
      {shares.length === 0 ? (
        <div className="flex items-center gap-3 px-4 py-4 text-small text-steel">
          <Link2 className="h-4 w-4 shrink-0" />
          {enabled ? "No active share links." : "Share links work while remote access is on."}
        </div>
      ) : (
        shares.map((s) => {
          const title = s.agentTitle ?? titles[shares.indexOf(s)] ?? "Deleted agent";
          return (
            <div key={s.id} className="flex items-center gap-3 px-4 py-3">
              <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-raised text-steel">
                <Link2 className="h-4 w-4" />
              </span>
              <div className="min-w-0 flex-1">
                <div className="truncate text-body font-medium">{title}</div>
                <div className="flex min-w-0 items-center gap-1.5 text-meta text-steel">
                  <span className="shrink-0">Created {relativeTimeLong(s.createdAt, now)}</span>
                  <span className="text-line-strong">·</span>
                  <span className="shrink-0">Expires {new Date(s.expiresAt).toLocaleString()}</span>
                </div>
              </div>
              <Tooltip content="Revoke link">
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label={`Revoke share link for ${title}`}
                  disabled={revoking === s.id}
                  onClick={() => void revoke(s)}
                  className="hover:text-err"
                >
                  {revoking === s.id ? <Spinner className="h-3.5 w-3.5" /> : <Trash2 className="!h-3.5 !w-3.5" />}
                </Button>
              </Tooltip>
            </div>
          );
        })
      )}
    </SettingGroup>
  );
}

function DevicesGroup({
  devices,
  currentDeviceId,
  onChanged,
  onUnpairAll,
  rotating,
}: {
  devices: RemoteDevice[];
  /** The device this browser is (the UI served by kvistcode-server); null in the desktop app. */
  currentDeviceId: string | null;
  onChanged: (status: RemoteStatus) => void;
  onUnpairAll: () => void;
  rotating: boolean;
}) {
  const now = useNow();
  const [revoking, setRevoking] = useState<string | null>(null);
  const [confirmSelf, setConfirmSelf] = useState<RemoteDevice | null>(null);

  const revoke = async (device: RemoteDevice) => {
    setRevoking(device.id);
    try {
      const status = await api.remoteRevokeDevice(device.id);
      if (device.id === currentDeviceId) {
        // This browser just lost access: back to the pairing screen.
        forgetThisBrowser();
        reloadPage();
        return;
      }
      onChanged(status);
      toast("Device unpaired", { description: `${device.name} lost access immediately.` });
    } catch (e) {
      toast.error("Couldn't unpair the device", { description: errorMessage(e) });
    } finally {
      setRevoking(null);
    }
  };

  return (
    <SettingGroup
      title="Paired devices"
      description="Each device has its own key. Revoke one to sign it out right away."
    >
      {devices.length === 0 ? (
        <div className="flex items-center gap-3 px-4 py-4 text-small text-steel">
          <Smartphone className="h-4 w-4 shrink-0" />
          No paired devices. Scan the pairing code with your phone.
        </div>
      ) : (
        <>
          {devices.map((d) => (
            <DeviceRow
              key={d.id}
              device={d}
              now={now}
              current={d.id === currentDeviceId}
              revoking={revoking === d.id}
              onRevoke={() => (d.id === currentDeviceId ? setConfirmSelf(d) : void revoke(d))}
              onChanged={onChanged}
            />
          ))}
          <div className="flex justify-end px-4 py-2.5">
            <NeedsCommand command="remote_rotate_token">
              <Button size="sm" variant="danger" disabled={rotating} onClick={onUnpairAll}>
                {rotating ? <Spinner className="h-3.5 w-3.5 text-current" /> : <Unplug className="!h-3.5 !w-3.5" />}
                Unpair all devices
              </Button>
            </NeedsCommand>
          </div>
        </>
      )}
      <ConfirmDialog
        open={confirmSelf !== null}
        onOpenChange={(open) => {
          if (!open) setConfirmSelf(null);
        }}
        danger
        busy={revoking !== null}
        title="Sign out this browser?"
        description="This is the browser you're using. It loses access right away; to use it again, pair it with a new code."
        confirmLabel="Sign out this browser"
        onConfirm={() => {
          const d = confirmSelf;
          setConfirmSelf(null);
          if (d) void revoke(d);
        }}
      />
    </SettingGroup>
  );
}

const LEVEL_LABEL: Record<RemoteDevice["level"], string> = { full: "Full access", phone: "Phone access" };

/** One paired device: its name (renamed in place), its access level, and Revoke. */
function DeviceRow({
  device: d,
  now,
  current,
  revoking,
  onRevoke,
  onChanged,
}: {
  device: RemoteDevice;
  now: number;
  /** It is this browser, which can't change its own access. */
  current: boolean;
  revoking: boolean;
  onRevoke: () => void;
  onChanged: (status: RemoteStatus) => void;
}) {
  const [name, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmFull, setConfirmFull] = useState(false);
  // Esc unmounts the field, and a field removed while focused can still fire its blur: don't save then.
  const cancelled = useRef(false);

  const rename = async () => {
    const next = name?.trim() ?? "";
    setName(null);
    if (cancelled.current) return;
    if (!next || next === d.name) return;
    setBusy(true);
    try {
      onChanged(await api.remoteRenameDevice(d.id, next));
    } catch (e) {
      toast.error("Couldn't rename the device", { description: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };
  const setLevel = async (level: RemoteDevice["level"]) => {
    setBusy(true);
    try {
      onChanged(await api.remoteSetDeviceLevel(d.id, level));
      toast(level === "full" ? `${d.name} has full access` : `${d.name} has phone access`);
    } catch (e) {
      toast.error("Couldn't change the device's access", { description: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-2 px-4 py-3">
      <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-raised text-steel">
        <Smartphone className="h-4 w-4" />
      </span>
      <div className="min-w-0 flex-1 basis-[200px]">
        <div className="flex min-w-0 items-center gap-2">
          {name !== null ? (
            <Input
              autoFocus
              aria-label="Device name"
              value={name}
              maxLength={40}
              onChange={(e) => setName(e.target.value)}
              onBlur={() => void rename()}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                if (e.key === "Escape") {
                  cancelled.current = true;
                  setName(null);
                }
              }}
              className="h-7 w-[220px] text-body"
            />
          ) : (
            <span className="truncate text-body font-medium">{d.name}</span>
          )}
          <span
            className={cn(
              "shrink-0 rounded-full border px-1.5 text-meta",
              d.level === "full" ? "border-accent/30 bg-accent/10 text-accent" : "border-line-strong text-muted",
            )}
          >
            {LEVEL_LABEL[d.level]}
          </span>
          {current && <span className="shrink-0 text-meta text-steel">This browser</span>}
        </div>
        <div className="text-meta text-steel">
          {d.lastSeen > 0 ? `Last seen ${relativeTimeLong(d.lastSeen, now)}` : "Not seen yet"} · paired{" "}
          {relativeTimeLong(d.createdAt, now)}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <NeedsCommand command="remote_rename_device">
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={`Rename ${d.name}`}
            title="Rename"
            disabled={busy || name !== null}
            onClick={() => {
              cancelled.current = false;
              setName(d.name);
            }}
          >
            <Pencil />
          </Button>
        </NeedsCommand>
        {!current && (
          <NeedsCommand command="remote_set_device_level">
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => (d.level === "full" ? void setLevel("phone") : setConfirmFull(true))}
            >
              {d.level === "full" ? "Limit to phone access" : "Give full access"}
            </Button>
          </NeedsCommand>
        )}
        <NeedsCommand command="remote_revoke_device">
          <Button
            size="sm"
            variant="ghost"
            aria-label={`Revoke ${d.name}`}
            disabled={revoking}
            onClick={onRevoke}
            className="hover:text-err"
          >
            {revoking ? <Spinner className="h-3.5 w-3.5" /> : <Trash2 className="!h-3.5 !w-3.5" />}
            Revoke
          </Button>
        </NeedsCommand>
      </div>
      <ConfirmDialog
        open={confirmFull}
        onOpenChange={setConfirmFull}
        title={`Give ${d.name} full access?`}
        description={`It can then change every setting, manage accounts and keys, and run commands on ${isServerHost() ? "the server" : "this computer"} through agents, terminals and MCP servers.`}
        confirmLabel="Give full access"
        onConfirm={() => {
          setConfirmFull(false);
          void setLevel("full");
        }}
      />
    </div>
  );
}

/**
 * On kvistcode-server, how it is reached is set by the flags it starts with, so the page says how
 * it is reached now and how to start it for each other way in.
 */
function ServerReach({ reach, port, https }: { reach: Reach; port: number; https: boolean }) {
  return (
    // "Pair a phone…" lands here while there is no pairing code.
    <div data-settings-anchor={reach === "local" ? PAIRING_ANCHOR : undefined} className="scroll-mt-6">
      <SettingGroup>
        <SettingRow
          title={
            reach === "local"
              ? "Reached from the server only"
              : reach === "tailscale"
                ? "Reached through Tailscale"
                : `Reached through the local network (${https ? "HTTPS" : "plain HTTP"})`
          }
          description={
            reach === "lan" && https
              ? "Phones and computers on this network, encrypted with the server's own certificate."
              : REACH_HELP[reach]
          }
        >
          <span className="text-caption text-muted tabular">Port {port}</span>
        </SettingRow>
        <SettingRow
          stack
          title="Change it"
          description="Restart kvistcode-server with one of these, keeping any other flags it uses (like --data-dir). If it runs as a service, change its service file."
        >
          <div className="w-full space-y-1.5">
            {reachCommands(reach, https).map((c) => (
              <div key={c.reach} className="flex flex-wrap items-center gap-2">
                <span className="w-[110px] shrink-0 text-caption text-muted">{c.label}</span>
                <code className="rounded-md border border-line bg-base px-2 py-1 font-mono text-caption text-fg">
                  {c.command}
                </code>
                <CopyButton text={c.command} label="" ariaLabel={`Copy the command for ${c.label}`} />
              </div>
            ))}
          </div>
        </SettingRow>
      </SettingGroup>
    </div>
  );
}
