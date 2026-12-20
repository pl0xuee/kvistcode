import { afterEach, describe, expect, it, vi } from "vitest";
import indexHtml from "../../index.html?raw";
import { APPEARANCE_KEY, THEME_COLOR, parseAppearance, resolveTheme, setAppearance } from "./appearance";

function fakePage(systemLight: boolean) {
  const store = new Map<string, string>();
  const metas: Record<string, string> = { "theme-color": THEME_COLOR.dark, "color-scheme": "dark" };
  const root = { dataset: { theme: "gunmetal" } as Record<string, string> };
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => store.set(k, v),
    removeItem: (k: string) => store.delete(k),
  });
  vi.stubGlobal("matchMedia", () => ({ matches: systemLight }));
  vi.stubGlobal("document", {
    documentElement: root,
    querySelector: (sel: string) => {
      const name = /name="([^"]+)"/.exec(sel)?.[1] ?? "";
      return { setAttribute: (_: string, v: string) => (metas[name] = v) };
    },
  });
  return { store, metas, root };
}

afterEach(() => vi.unstubAllGlobals());

describe("appearance", () => {
  it("follows the system unless a theme is picked", () => {
    expect(parseAppearance(null)).toBe("system");
    expect(parseAppearance("sepia")).toBe("system");
    expect(resolveTheme("system", true)).toBe("light");
    expect(resolveTheme("system", false)).toBe("dark");
    expect(resolveTheme("dark", true)).toBe("dark");
    expect(resolveTheme("light", false)).toBe("light");
  });

  it("switches the page and the browser's colours, and remembers the pick", () => {
    const page = fakePage(false);
    setAppearance("light");
    expect(page.root.dataset.theme).toBe("titanium");
    expect(page.metas).toEqual({ "theme-color": THEME_COLOR.light, "color-scheme": "light" });
    expect(page.store.get(APPEARANCE_KEY)).toBe("light");
    setAppearance("system");
    expect(page.root.dataset.theme).toBe("gunmetal");
    expect(page.store.has(APPEARANCE_KEY)).toBe(false);
  });

  it("matches the first paint in index.html", () => {
    expect(indexHtml).toContain(`localStorage.getItem("${APPEARANCE_KEY}")`);
    expect(indexHtml).toContain(`"theme-color", "${THEME_COLOR.light}"`);
    expect(indexHtml).toContain(`<meta name="theme-color" content="${THEME_COLOR.dark}" />`);
  });
});
