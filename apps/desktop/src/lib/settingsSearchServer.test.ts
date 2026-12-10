import { describe, expect, it } from "vitest";
import { searchSettings } from "./settingsPages";

describe("settings search in the browser app", () => {
  it("doesn't offer the interface scale, which only the desktop app shows", () => {
    expect(searchSettings("interface scale", 8, false)[0]).toMatchObject({ label: "Interface scale" });
    expect(searchSettings("interface scale", 8, true).map((e) => e.label)).not.toContain("Interface scale");
    expect(searchSettings("zoom", 8, true).map((e) => e.label)).not.toContain("Interface scale");
    // Everything else is still found.
    expect(searchSettings("theme", 8, true)[0]).toMatchObject({ label: "Theme" });
  });
});
