import { describe, expect, it } from "vitest";
import type { ServerStatus } from "./status";
import { serverStatusRows, uptimeText } from "./statusRows";

const NOW = 1_800_000_000_000;
const base: ServerStatus = {
  version: "1.2.0",
  mode: "Tailscale",
  address: "https://box.tail1234.ts.net",
  startedAt: NOW - 7_200_000,
  uptimeSecs: 7_200,
  lastRestart: "Update from 1.1.4",
  autoUpdate: true,
  lastCheck: NOW - 3_600_000,
  updateAvailable: null,
  updateWaiting: null,
  tailscale: "on",
  fullDevices: 1,
  phoneDevices: 2,
  agentsWorking: 3,
  agentsWaiting: 1,
};
const value = (s: ServerStatus, label: string) => serverStatusRows(s, NOW).find((r) => r.label === label)?.value;

describe("server status rows", () => {
  it("says how it is reached, how long it has run and why it restarted", () => {
    expect(value(base, "Reached through")).toBe("Tailscale (on) · https://box.tail1234.ts.net");
    expect(value(base, "Running for")).toBe("2 hours (Update from 1.1.4)");
    expect(value(base, "Paired devices")).toBe("1 with full access, 2 with phone access");
    expect(value(base, "Agents")).toBe("3 working, 1 waiting for you");
  });

  it("puts a waiting update first, then one that is out, then the update setting", () => {
    expect(value({ ...base, updateWaiting: "1.3.0", updateAvailable: "1.3.0" }, "Updates")).toMatch(
      /^1\.3\.0 is installed/,
    );
    expect(value({ ...base, updateAvailable: "1.3.0" }, "Updates")).toBe("1.3.0 is out");
    expect(value(base, "Updates")).toMatch(/^Automatic, last checked /);
    expect(value({ ...base, autoUpdate: null }, "Updates")).toBe("Off");
  });

  it("leaves out what the server doesn't know", () => {
    const rows = serverStatusRows(
      { ...base, uptimeSecs: null, address: null, tailscale: null, fullDevices: 0, phoneDevices: 0 },
      NOW,
    );
    expect(rows.map((r) => r.label)).not.toContain("Running for");
    expect(rows.find((r) => r.label === "Reached through")?.value).toBe("Tailscale");
    expect(rows.find((r) => r.label === "Paired devices")?.value).toBe("None");
  });

  it("rounds uptime to one unit", () => {
    expect(uptimeText(30)).toBe("under a minute");
    expect(uptimeText(61)).toBe("1 minute");
    expect(uptimeText(3 * 3600)).toBe("3 hours");
    expect(uptimeText(5 * 86400)).toBe("5 days");
  });
});
