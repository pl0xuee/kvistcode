// Paint the saved theme before the app loads so light themes never flash dark.
// index.html loads this as a plain file because the CSP allows no inline script.
// Keep in step with THEME_CACHE_KEY, resolveTheme and applyTheme in src/lib/themes.ts.
try {
  var t = localStorage.getItem("kvistcode.theme");
  if (t === "system") {
    t = window.matchMedia("(prefers-color-scheme: light)").matches ? "titanium" : "gunmetal";
  }
  if (t && /^[a-z]+$/.test(t)) {
    document.documentElement.dataset.theme = t;
    // The light themes (THEMES[].light in themes.ts): `data-scheme` drives the light-only styles.
    document.documentElement.dataset.scheme = /^(titanium|paper|lilac)$/.test(t) ? "light" : "dark";
  }
} catch (e) {}
// The same for the layout ("look"): see LOOK_KEY in src/lib/look.ts.
try {
  var l = localStorage.getItem("kvistcode.look");
  // Clean and Terminal share one layout; a saved "classic" or "minimal" opens as Clean (lookOf in look.ts).
  document.documentElement.dataset.look = "minimal";
  document.documentElement.dataset.chat = l === "terminal" ? "terminal" : "clean";
} catch (e) {}
