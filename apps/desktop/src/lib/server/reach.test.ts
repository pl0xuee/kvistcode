import { describe, expect, it } from "vitest";
import { reachCommands } from "./reach";

const reaches = (r: Parameters<typeof reachCommands>[0], https = false) => reachCommands(r, https).map((c) => c.reach);

describe("reachCommands", () => {
  it("offers every other way in, not the current one", () => {
    expect(reaches("local")).toEqual(["tailscale", "lan"]);
    expect(reaches("tailscale")).toEqual(["local", "lan"]);
    expect(reaches("lan", true)).toEqual(["local", "tailscale"]);
  });

  it("offers HTTPS to a server on plain-HTTP LAN", () => {
    expect(reaches("lan", false)).toEqual(["local", "tailscale", "lan"]);
    expect(reachCommands("lan", false).find((c) => c.reach === "lan")?.command).toBe("kvistcode-server --lan --https");
  });
});
