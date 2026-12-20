// How kvistcode-server is reached is set by the flags it starts with (they aren't remembered
// between starts), so Settings → Phone & remote offers the command for each other way in.

export type Reach = "local" | "tailscale" | "lan";

const COMMAND: Record<Reach, string> = {
  local: "kvistcode-server",
  tailscale: "kvistcode-server --tailscale",
  lan: "kvistcode-server --lan --https",
};

const LABEL: Record<Reach, string> = { local: "Server only", tailscale: "Tailscale", lan: "Local network" };

/** The commands for every other way in. Plain-HTTP LAN also gets the LAN one: it adds --https. */
export function reachCommands(reach: Reach, https: boolean): { reach: Reach; label: string; command: string }[] {
  return (Object.keys(COMMAND) as Reach[])
    .filter((r) => r !== reach || (r === "lan" && !https))
    .map((r) => ({ reach: r, label: LABEL[r], command: COMMAND[r] }));
}
