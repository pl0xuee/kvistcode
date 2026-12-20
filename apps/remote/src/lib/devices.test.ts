import { describe, expect, it } from "vitest";
import { deviceIcon, deviceLine, parseDeviceList, sortDevices } from "./devices";

const raw = {
  enabled: true,
  devices: [
    { id: "old", name: "iPad", createdAt: 1, lastSeen: 50, level: "phone" },
    { id: "me", name: "Pixel", createdAt: 2, lastSeen: 10, level: "phone" },
    { id: "lap", name: "Laptop", createdAt: 3, lastSeen: 90, level: "full" },
    { id: 7, name: "broken" },
  ],
  currentDeviceId: "me",
  pairingUrl: null,
  qrSvg: null,
};

describe("paired devices", () => {
  it("reads what remote_status sends and skips what it can't", () => {
    const list = parseDeviceList(raw);
    expect(list?.devices.map((d) => d.id)).toEqual(["old", "me", "lap"]);
    expect(list?.currentDeviceId).toBe("me");
    expect(list?.pairingUrl).toBeNull();
    expect(parseDeviceList({ enabled: true })).toBeNull();
    expect(parseDeviceList(null)).toBeNull();
  });

  it("lists this device first, then the most recently seen", () => {
    const list = parseDeviceList(raw)!;
    expect(sortDevices(list).map((d) => d.id)).toEqual(["me", "lap", "old"]);
  });

  it("says the access level and when it was last seen", () => {
    const [, me, lap] = parseDeviceList(raw)!.devices;
    expect(deviceLine(lap, () => "3 hr ago")).toBe("Full access · seen 3 hr ago");
    expect(deviceLine({ ...me, lastSeen: 0 }, () => "x")).toBe("Phone access · not seen yet");
  });

  it("picks the icon from the device's name", () => {
    expect(deviceIcon("iPhone")).toBe("phone");
    expect(deviceIcon("Pixel 8 · Chrome")).toBe("phone");
    expect(deviceIcon("Work laptop · Firefox")).toBe("laptop");
    expect(deviceIcon("Chrome on Linux")).toBe("laptop");
  });
});
