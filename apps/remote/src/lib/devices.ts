/**
 * The devices paired with the computer, as `remote_status` lists them (read and signed out through lib/commands).
 */

export type DeviceLevel = "phone" | "full";

export interface PairedDevice {
  id: string;
  name: string;
  createdAt: number;
  /** Unix ms of the last request; 0 = not seen since pairing. */
  lastSeen: number;
  level: DeviceLevel;
}

/** What the phone reads of `remote_status`. The pairing link is only sent to a device with full access. */
export interface DeviceList {
  devices: PairedDevice[];
  currentDeviceId: string | null;
  /** A one-time link that pairs another device with phone access (valid 5 minutes). */
  pairingUrl: string | null;
  qrSvg: string | null;
  pairingExpiresAt: number | null;
}

export function parseDeviceList(raw: unknown): DeviceList | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (!Array.isArray(r.devices)) return null;
  const devices = r.devices.flatMap((d): PairedDevice[] => {
    if (!d || typeof d !== "object") return [];
    const x = d as Record<string, unknown>;
    if (typeof x.id !== "string" || typeof x.name !== "string") return [];
    return [
      {
        id: x.id,
        name: x.name,
        createdAt: typeof x.createdAt === "number" ? x.createdAt : 0,
        lastSeen: typeof x.lastSeen === "number" ? x.lastSeen : 0,
        level: x.level === "full" ? "full" : "phone",
      },
    ];
  });
  const str = (v: unknown) => (typeof v === "string" && v ? v : null);
  return {
    devices,
    currentDeviceId: str(r.currentDeviceId),
    pairingUrl: str(r.pairingUrl),
    qrSvg: str(r.qrSvg),
    pairingExpiresAt: typeof r.pairingExpiresAt === "number" ? r.pairingExpiresAt : null,
  };
}

/** This device first, then the most recently seen. */
export function sortDevices(list: DeviceList): PairedDevice[] {
  const mine = (d: PairedDevice) => (d.id === list.currentDeviceId ? 1 : 0);
  return [...list.devices].sort((a, b) => mine(b) - mine(a) || b.lastSeen - a.lastSeen || b.createdAt - a.createdAt);
}

/** "Seen 5 min ago" style line for one device. */
export function deviceLine(d: PairedDevice, relative: (ts: number) => string): string {
  const access = d.level === "full" ? "Full access" : "Phone access";
  return `${access} · ${d.lastSeen > 0 ? `seen ${relative(d.lastSeen)}` : "not seen yet"}`;
}

/** Guess the kind of device from its name; access level says nothing about it. */
export function deviceIcon(name: string): "phone" | "laptop" {
  return /iphone|ipad|android|pixel|galaxy|phone|tablet|mobile/i.test(name) ? "phone" : "laptop";
}
