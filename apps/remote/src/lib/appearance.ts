/**
 * Light or dark: "System" follows the phone's setting, or the user picks one. The shared tokens carry both
 * palettes (Gunmetal dark, Titanium light); this sets `data-theme` on <html>, the browser chrome's colour and
 * the manifest, whose colours an installed app's splash screen uses.
 * index.html's first script does the same before the first paint, so keep the two in step (appearance.test.ts
 * checks the key and colours).
 */
export type Appearance = "system" | "dark" | "light";
export type Theme = "dark" | "light";

export const APPEARANCE_KEY = "kvistcode.appearance";
/** The page background (--bg-0 in styles/tokens.css) of each theme, for the browser's toolbar and status bar. */
export const THEME_COLOR: Record<Theme, string> = { dark: "#0b0d10", light: "#e8ebef" };
/** The light manifest has the light page colour as its splash background (`manifest_json` in kvistcode-remote). */
export const MANIFEST_HREF: Record<Theme, string> = {
  dark: "/manifest.webmanifest",
  light: "/manifest.webmanifest?scheme=light",
};
const DATA_THEME: Record<Theme, string> = { dark: "gunmetal", light: "titanium" };
const LIGHT_QUERY = "(prefers-color-scheme: light)";

export function parseAppearance(raw: string | null | undefined): Appearance {
  return raw === "dark" || raw === "light" ? raw : "system";
}

export function resolveTheme(appearance: Appearance, systemIsLight: boolean): Theme {
  return appearance === "system" ? (systemIsLight ? "light" : "dark") : appearance;
}

export function readAppearance(): Appearance {
  try {
    return parseAppearance(localStorage.getItem(APPEARANCE_KEY));
  } catch {
    return "system";
  }
}

const systemIsLight = () => typeof matchMedia === "function" && matchMedia(LIGHT_QUERY).matches;

function applyTheme(theme: Theme) {
  const root = document.documentElement;
  if (root.dataset.theme === DATA_THEME[theme]) return;
  root.dataset.theme = DATA_THEME[theme];
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", THEME_COLOR[theme]);
  document.querySelector('meta[name="color-scheme"]')?.setAttribute("content", theme);
  document.querySelector('link[rel="manifest"]')?.setAttribute("href", MANIFEST_HREF[theme]);
}

export function setAppearance(appearance: Appearance) {
  try {
    if (appearance === "system") localStorage.removeItem(APPEARANCE_KEY);
    else localStorage.setItem(APPEARANCE_KEY, appearance);
  } catch {
    // Private mode: the choice lasts until the page reloads.
  }
  applyTheme(resolveTheme(appearance, systemIsLight()));
}

/** Follows the phone's light/dark switch while "System" is picked. */
export function followSystemTheme() {
  if (typeof matchMedia !== "function") return;
  const update = () => applyTheme(resolveTheme(readAppearance(), systemIsLight()));
  matchMedia(LIGHT_QUERY).addEventListener?.("change", update);
  update();
}
