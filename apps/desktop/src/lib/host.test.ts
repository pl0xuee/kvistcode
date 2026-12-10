import { afterEach, describe, expect, it, vi } from "vitest";
import { capabilityOn, commandAvailable, type Capability } from "./capabilities";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.resetModules();
});

describe("detectHost", () => {
  it("is the mock in a plain browser and in tests", async () => {
    const { detectHost, host } = await import("./host");
    expect(detectHost()).toBe("mock");
    expect(host).toBe("mock");
  });

  it("is the desktop app when Tauri's internals are there", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const { detectHost } = await import("./host");
    expect(detectHost()).toBe("tauri");
  });

  it("is the server build with --mode server", async () => {
    vi.stubEnv("VITE_KVISTCODE_HOST", "server");
    const { detectHost, host, isServerHost } = await import("./host");
    expect(detectHost()).toBe("server");
    expect(host).toBe("server");
    expect(isServerHost()).toBe(true);
  });

  it("prefers the desktop app even in a server build", async () => {
    vi.stubEnv("VITE_KVISTCODE_HOST", "server");
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const { detectHost } = await import("./host");
    expect(detectHost()).toBe("tauri");
  });
});

describe("capabilities", () => {
  const all: Capability[] = ["voice", "updater", "openInEditor", "windowControls"];

  it("are all there in the desktop app and the mock", () => {
    for (const name of all) {
      expect(capabilityOn("tauri", name).available).toBe(true);
      expect(capabilityOn("mock", name).available).toBe(true);
    }
  });

  it("are greyed out on the server, each with a reason", () => {
    for (const name of all) {
      const c = capabilityOn("server", name);
      expect(c.available).toBe(false);
      if (!c.available) expect(c.reason.length).toBeGreaterThan(5);
    }
  });

  it("allows every command outside the server", () => {
    expect(commandAvailable("anything_at_all")).toBe(true);
  });
});
