import { describe, expect, it } from "vitest";
import { takesSaved } from "./formSync";

interface Cfg {
  cmd: string;
}
const cfg = (cmd: string): Cfg => ({ cmd });
const takes = (draft: string, before: string | null, now: string) =>
  takesSaved(cfg(draft), before === null ? null : cfg(before), cfg(now), (a, b) => a.cmd.trim() === b.cmd.trim());

describe("a settings form and the saved value", () => {
  it("shows what is saved when the project is opened", () => {
    expect(takes("typed for another project", null, "npm ci")).toBe(true);
  });
  it("keeps what was typed when some other setting changed", () => {
    expect(takes("npm ci && make", "npm ci", "npm ci")).toBe(false);
    // Not even a space being typed goes away.
    expect(takes("npm ci ", "npm ci", "npm ci")).toBe(false);
  });
  it("follows a change made elsewhere, unless there are unsaved edits", () => {
    expect(takes("npm ci", "npm ci", "yarn")).toBe(true);
    expect(takes("npm ci && make", "npm ci", "yarn")).toBe(false);
  });
  it("takes its own save, but not over what was typed since", () => {
    expect(takes("yarn", "npm ci", "yarn")).toBe(true);
    expect(takes("yarn && make", "npm ci", "yarn")).toBe(false);
  });
});
