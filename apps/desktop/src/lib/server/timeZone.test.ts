import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connect } from "./gate";
import { configureServer } from "./transport";
import { getServerTimeZone, setServerTimeZone } from "../utils";

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });

/** A kvistcode-server whose session reports `timeZone` (absent when undefined). */
function fakeServer(timeZone?: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      if (url === "/api/session")
        return json({ scope: "owner", agentId: null, version: "1.1.2", headless: true, level: "full", timeZone });
      if (url === "/api/invoke") return json({ level: "full", commands: {} });
      return json({ error: "Not found" }, 404);
    }),
  );
}

beforeEach(() => {
  setServerTimeZone(null);
  configureServer(null);
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("the server's time zone (quiet hours for pushes and webhooks follow it)", () => {
  it("is remembered from the session", async () => {
    fakeServer("Europe/Oslo, UTC+01:00");
    const s = await connect("owner-token-1");
    expect(s).toMatchObject({ kind: "ready", session: { timeZone: "Europe/Oslo, UTC+01:00" } });
    expect(getServerTimeZone()).toBe("Europe/Oslo, UTC+01:00");
  });

  it("is unknown from older servers or odd answers", async () => {
    fakeServer(undefined);
    await connect("owner-token-1");
    expect(getServerTimeZone()).toBeNull();
    fakeServer(7);
    await connect("owner-token-1");
    expect(getServerTimeZone()).toBeNull();
  });
});
