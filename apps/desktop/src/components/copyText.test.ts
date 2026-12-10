import { afterEach, describe, expect, it, vi } from "vitest";
import { copyText } from "./CopyButton";

/** Just enough of a document for the selection fallback: records what `copy` would copy. */
function fakeDocument(opts: { inDialog?: boolean; copyWorks?: boolean } = {}) {
  const copied: string[] = [];
  const parents: string[] = [];
  let selected: { value: string } | null = null;
  const container = (name: string) => ({
    appendChild: (el: { parent?: string }) => {
      el.parent = name;
      parents.push(name);
    },
  });
  const dialog = container("dialog");
  const focused = { focus: vi.fn(), closest: () => (opts.inDialog ? dialog : null) };
  const doc = {
    activeElement: focused,
    body: container("body"),
    createElement: () => {
      const el = {
        value: "",
        style: { cssText: "" },
        setAttribute: () => {},
        select: () => (selected = el),
        remove: () => (selected = null),
      };
      return el;
    },
    execCommand: (cmd: string) => {
      if (cmd !== "copy" || opts.copyWorks === false || !selected) return false;
      copied.push(selected.value);
      return true;
    },
  };
  return { doc, copied, parents, focused };
}

afterEach(() => vi.unstubAllGlobals());

describe("copyText", () => {
  it("uses the async clipboard when there is one", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const f = fakeDocument();
    vi.stubGlobal("document", f.doc);
    expect(await copyText("hi")).toBe(true);
    expect(writeText).toHaveBeenCalledWith("hi");
    expect(f.copied).toEqual([]);
  });

  it("falls back to a selection where there is none (plain-HTTP pages)", async () => {
    vi.stubGlobal("navigator", {});
    const f = fakeDocument();
    vi.stubGlobal("document", f.doc);
    expect(await copyText("http://192.168.1.5:47821/#pair=x")).toBe(true);
    expect(f.copied).toEqual(["http://192.168.1.5:47821/#pair=x"]);
    expect(f.parents).toEqual(["body"]);
    // Focus goes back where it was.
    expect(f.focused.focus).toHaveBeenCalled();
  });

  it("falls back when the browser refuses, and copies inside an open dialog", async () => {
    vi.stubGlobal("navigator", { clipboard: { writeText: vi.fn().mockRejectedValue(new Error("denied")) } });
    const f = fakeDocument({ inDialog: true });
    vi.stubGlobal("document", f.doc);
    expect(await copyText("secret-ish")).toBe(true);
    expect(f.parents).toEqual(["dialog"]);
  });

  it("says so when nothing works", async () => {
    vi.stubGlobal("navigator", {});
    vi.stubGlobal("document", fakeDocument({ copyWorks: false }).doc);
    expect(await copyText("x")).toBe(false);
  });
});
