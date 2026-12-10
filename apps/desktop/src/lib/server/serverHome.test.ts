import { describe, expect, it } from "vitest";
import { prettyPath, setServerHome } from "../utils";

describe("~ in the UI served by kvistcode-server", () => {
  it("is the server's home folder, not any /home/<user>", () => {
    setServerHome("/var/lib/kvistcode/");
    expect(prettyPath("/var/lib/kvistcode")).toBe("~");
    expect(prettyPath("/var/lib/kvistcode/Projects/shop")).toBe("~/Projects/shop");
    // Another user's folder, or a name that only starts the same, stays whole.
    expect(prettyPath("/home/alice/shop")).toBe("/home/alice/shop");
    expect(prettyPath("/var/lib/kvistcode-old/x")).toBe("/var/lib/kvistcode-old/x");
  });

  it("shortens nothing when the server has no usable home", () => {
    setServerHome("/");
    expect(prettyPath("/home/alice/shop")).toBe("/home/alice/shop");
    setServerHome(null);
    expect(prettyPath("/srv/x")).toBe("/srv/x");
  });

  it("works with Windows paths", () => {
    setServerHome("C:\\Users\\kv");
    expect(prettyPath("C:\\Users\\kv\\Projects")).toBe("~\\Projects");
    expect(prettyPath("C:\\Users\\other\\x")).toBe("C:\\Users\\other\\x");
  });
});
