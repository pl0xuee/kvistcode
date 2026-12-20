import { describe, expect, it } from "vitest";
import { secretStoreLabel } from "./secretStore";

describe("secretStoreLabel", () => {
  it("names the OS keychain on the desktop and the private file on the server", () => {
    expect(secretStoreLabel(false)).toBe("your OS keychain");
    expect(secretStoreLabel(true)).toMatch(/^a private file on the server \(secrets\.json/);
    expect(secretStoreLabel(true)).not.toMatch(/keychain/);
  });
});
