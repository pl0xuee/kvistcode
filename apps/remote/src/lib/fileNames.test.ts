import { describe, expect, it } from "vitest";
import { fileNames } from "./format";

describe("fileNames", () => {
  it("shows two basenames and counts the rest", () => {
    expect(fileNames(["src/a/Composer.tsx", "src/lib/api.ts", "README.md", "x/y.ts"])).toBe("Composer.tsx, api.ts +2");
  });
  it("lists short sets whole", () => {
    expect(fileNames(["src/api.ts"])).toBe("api.ts");
    expect(fileNames(["a.ts", "b/c.ts"])).toBe("a.ts, c.ts");
    expect(fileNames([])).toBe("");
  });
});
