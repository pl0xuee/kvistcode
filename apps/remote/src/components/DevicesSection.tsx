import { useEffect, useState } from "react";
import { confirmAction } from "@/lib/confirm";
import { loadDevices, revokeDevice, useCan } from "@/lib/commands";
import { deviceIcon, deviceLine, sortDevices, type DeviceList, type PairedDevice } from "@/lib/devices";
import { relativeTimeLong } from "@/lib/format";
import { useStore } from "@/lib/store";
import { CopyButton } from "./CopyButton";
import { Icon } from "./Icon";
import { Button } from "./ui";

/**
 * "Paired devices" in the phone's settings: every phone and browser paired with the computer. A device with full
 * access can sign another one out and show a code to pair one more; with phone access the list is read-only.
 * Hidden where the server doesn't list devices (an older one).
 */
export function DevicesSection() {
  const canList = useCan("remote_status");
  const canRevoke = useCan("remote_revoke_device");
  const [list, setList] = useState<DeviceList | null>(null);
  const [pairing, setPairing] = useState(false);
  useEffect(() => {
    if (!canList) return;
    let live = true;
    void loadDevices().then((l) => live && l && setList(l));
    return () => {
      live = false;
    };
  }, [canList]);
  if (!canList || !list) return null;

  const revoke = async (d: PairedDevice) => {
    const ok = await confirmAction({
      title: `Sign out ${d.name}?`,
      body: "It loses access right away. To use it again, pair it again.",
      confirmLabel: "Sign out",
      destructive: true,
    });
    if (!ok) return;
    const next = await revokeDevice(d.id);
    if (next) setList(next);
  };

  const devices = sortDevices(list);
  return (
    <section aria-labelledby="devices-label" className="border-t border-line/70 py-3">
      <p id="devices-label" className="text-copy text-muted">
        Paired devices
      </p>
      <ul className="mt-1 divide-y divide-line/70">
        {devices.map((d) => (
          <DeviceRow key={d.id} device={d} mine={d.id === list.currentDeviceId} onRevoke={canRevoke && d.id !== list.currentDeviceId ? () => void revoke(d) : null} />
        ))}
      </ul>
      {canRevoke &&
        list.pairingUrl &&
        (pairing ? (
          <PairAnother url={list.pairingUrl} qrSvg={list.qrSvg} onDone={() => setPairing(false)} />
        ) : (
          <Button size="sm" variant="secondary" icon="qr" className="mt-2" onClick={() => setPairing(true)}>
            Pair another device
          </Button>
        ))}
    </section>
  );
}

function DeviceRow({ device, mine, onRevoke }: { device: PairedDevice; mine: boolean; onRevoke: (() => void) | null }) {
  const busy = useStore((s) => !!s.busy[`revoke:${device.id}`]);
  return (
    <li className="flex min-h-14 items-center gap-3 py-2">
      <Icon name={deviceIcon(device.name)} size={18} className="shrink-0 text-steel" />
      <div className="min-w-0 flex-1">
        <p className="flex min-w-0 items-baseline gap-2 text-copy text-fg">
          <span className="truncate">{device.name}</span>
          {mine && <span className="shrink-0 text-caption text-accent">This device</span>}
        </p>
        <p className="truncate text-caption text-steel">{deviceLine(device, relativeTimeLong)}</p>
      </div>
      {onRevoke && (
        <Button size="sm" variant="ghost" loading={busy} aria-label={`Sign out ${device.name}`} onClick={onRevoke}>
          Sign out
        </Button>
      )}
    </li>
  );
}

/** The one-time code for another device: it pairs with phone access, once, within 5 minutes. */
function PairAnother({ url, qrSvg, onDone }: { url: string; qrSvg: string | null; onDone: () => void }) {
  return (
    <div className="mt-2 rounded-xl border border-line bg-panel p-3">
      {qrSvg && (
        <img
          src={`data:image/svg+xml;utf8,${encodeURIComponent(qrSvg)}`}
          alt="QR code for the pairing link"
          width={176}
          height={176}
          className="mx-auto rounded-lg bg-white p-2"
        />
      )}
      <p className="mt-3 text-body text-fg">Scan it with the other device's camera. The link works once, for 5 minutes, and gives phone access.</p>
      <div className="mt-2 flex min-w-0 items-center gap-1 rounded-lg border border-line bg-base py-1 pr-1 pl-2.5">
        <span className="selectable min-w-0 flex-1 truncate font-mono text-caption text-fg">{url}</span>
        <CopyButton text={url} label="Copy link" />
      </div>
      <Button size="sm" variant="ghost" className="mt-2" onClick={onDone}>
        Done
      </Button>
    </div>
  );
}
