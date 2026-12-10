import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connect } from "./gate";
import { serverCertificate, setServerCertificate } from "./certificate";
import { configureServer } from "./transport";

const FINGERPRINT = Array.from({ length: 32 }, (_, i) => i.toString(16).padStart(2, "0").toUpperCase()).join(":");
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });

/** A kvistcode-server whose session reports `tlsFingerprint` (absent when undefined). */
function fakeServer(tlsFingerprint?: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      if (url === "/api/session")
        return json({ scope: "owner", agentId: null, version: "1.1.0", headless: true, level: "full", tlsFingerprint });
      if (url === "/api/invoke") return json({ level: "full", commands: {} });
      return json({ error: "Not found" }, 404);
    }),
  );
}

beforeEach(() => {
  setServerCertificate(null);
  configureServer(null);
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("the server's HTTPS certificate", () => {
  it("is remembered from the session when the server runs with --https", async () => {
    fakeServer(FINGERPRINT);
    const s = await connect("owner-token-1");
    expect(s).toMatchObject({ kind: "ready", session: { tlsFingerprint: FINGERPRINT } });
    expect(serverCertificate()).toBe(FINGERPRINT);
  });

  it("is null over plain HTTP and from older servers", async () => {
    fakeServer(null);
    await connect("owner-token-1");
    expect(serverCertificate()).toBeNull();
    fakeServer(undefined);
    const s = await connect("owner-token-1");
    expect(s).toMatchObject({ kind: "ready", session: { tlsFingerprint: null } });
    fakeServer(42);
    await connect("owner-token-1");
    expect(serverCertificate()).toBeNull();
  });
});
