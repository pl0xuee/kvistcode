// Commands that must not run twice when a request is retried (a new agent, a prompt): the
// transport sends each call of one with a fresh `idempotencyKey` beside its arguments, and retries
// with the same key after a dropped connection. The server runs a key once and answers a retry
// with the first result (crates/kvistcode-remote/src/commands/agents.rs, `once_per_key`).

/** The commands sent with a key. The server dedupes these; any other ignores the key. */
const ONCE = new Set(["create_agent", "send_prompt", "spawn_helper", "fork_agent", "handoff_agent"]);

/** What the server answers (409) to a retry while the first request still runs. */
export const IN_FLIGHT = "That request is still being processed.";

/** Network failures retried before giving up, and how long to wait for a request still running. */
const NETWORK_RETRIES = 3;
const IN_FLIGHT_WAIT_MS = 120_000;
const IN_FLIGHT_POLL_MS = 1_000;

export function needsKey(command: string): boolean {
  return ONCE.has(command);
}

/** A random key. `crypto.randomUUID` needs a secure context, and the server is often plain http on the LAN. */
export function newKey(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/** The arguments to send for `command`: with a fresh key when it is one that must run once. */
export function withKey(command: string, args: Record<string, unknown>): Record<string, unknown> {
  return needsKey(command) ? { ...args, idempotencyKey: newKey() } : args;
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

async function isInFlight(res: Response): Promise<boolean> {
  if (res.status !== 409) return false;
  try {
    const v = (await res.clone().json()) as { error?: unknown };
    return v.error === IN_FLIGHT;
  } catch {
    return false;
  }
}

/**
 * Sends a keyed request: again with the same body after a network failure (a few times, backing
 * off), and again while the server says the first one is still running. Rejects like `fetch`
 * when the server stays unreachable.
 */
export async function sendOnce(
  send: () => Promise<Response>,
  wait: (ms: number) => Promise<void> = sleep,
): Promise<Response> {
  let failures = 0;
  let waited = 0;
  for (;;) {
    let res: Response;
    try {
      res = await send();
    } catch (e) {
      if (failures >= NETWORK_RETRIES) throw e;
      await wait(500 * 2 ** failures);
      failures++;
      continue;
    }
    if (waited < IN_FLIGHT_WAIT_MS && (await isInFlight(res))) {
      await wait(IN_FLIGHT_POLL_MS);
      waited += IN_FLIGHT_POLL_MS;
      continue;
    }
    return res;
  }
}
