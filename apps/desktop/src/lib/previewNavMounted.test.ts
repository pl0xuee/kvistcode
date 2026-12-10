import { describe, expect, it } from "vitest";
import { previewSession } from "@/components/workspace/usePreviewPage";
import { devUrlFromPage } from "./previewNav";

const BASE = "http://server:8080/preview/abc123";

describe("previews served by kvistcode-server", () => {
  it("maps a page under the preview's address back to the dev server", () => {
    expect(devUrlFromPage(`${BASE}/settings?tab=2#x`, BASE, "http://localhost:5173")).toBe(
      "http://localhost:5173/settings?tab=2#x",
    );
    expect(devUrlFromPage(`${BASE}/`, BASE, "http://localhost:5173")).toBe("http://localhost:5173/");
    expect(devUrlFromPage(BASE, BASE, "http://localhost:5173")).toBe("http://localhost:5173/");
  });

  it("ignores pages outside it", () => {
    expect(devUrlFromPage("http://server:8080/desktop/", BASE, "http://localhost:5173")).toBeNull();
    expect(devUrlFromPage("http://server:8080/preview/abc1234/x", BASE, "http://localhost:5173")).toBeNull();
    expect(devUrlFromPage("http://elsewhere:8080/preview/abc123/x", BASE, "http://localhost:5173")).toBeNull();
  });

  it("keeps the desktop proxy's behaviour", () => {
    expect(devUrlFromPage("http://127.0.0.1:50000/a?b", "http://127.0.0.1:50000", "http://localhost:3000")).toBe(
      "http://localhost:3000/a?b",
    );
    expect(devUrlFromPage("http://127.0.0.1:50001/a", "http://127.0.0.1:50000", "http://localhost:3000")).toBeNull();
  });

  it("talks to a sandboxed page with origin null and *, on the server only", () => {
    const mounted = previewSession(
      { url: "/preview/abc123/", token: "t" },
      "http://localhost:5173",
      true,
      "http://server:8080/desktop/",
    );
    expect(mounted).toMatchObject({ origin: "null", target: "*", base: BASE, token: "t", simulated: false });
    const desktop = previewSession(
      { url: "http://127.0.0.1:50000/", token: "t" },
      "http://localhost:5173",
      false,
      "http://tauri.localhost/",
    );
    expect(desktop).toMatchObject({
      origin: "http://127.0.0.1:50000",
      target: "http://127.0.0.1:50000",
      base: "http://127.0.0.1:50000",
    });
  });
});
