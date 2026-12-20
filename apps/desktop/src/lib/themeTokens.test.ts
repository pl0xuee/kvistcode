/// <reference types="node" />
// Reads the stylesheets as files: vitest hands CSS imports (`?raw` included) to its CSS pipeline, which
// returns nothing in unit tests.
import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { describe, expect, it } from "vitest";
import { ACCOUNT_COLORS, LEGACY_ACCOUNT_COLORS, migrateAccountColor, STATUS } from "./providers";
import { THEMES } from "./themes";

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const tokensCss = read("../styles/tokens.css");
const globalsCss = read("../styles/globals.css");
const minimalTranscriptCss = read("../styles/minimal-transcript.css");
const themeInit = read("../../public/theme-init.js");
const dbRs = read("../../../../crates/kvistcode-core/src/db.rs");

/** Each theme's own hex variables, from its `[data-theme="id"] { … }` block in either file. */
function themeVars(id: string): Record<string, string> {
  const vars: Record<string, string> = {};
  const block = new RegExp(`\\[data-theme="${id}"\\]\\s*\\{([^}]*)\\}`);
  for (const css of [tokensCss, globalsCss]) {
    const m = block.exec(css);
    if (!m) continue;
    for (const [, k, v] of m[1].matchAll(/--([\w-]+):\s*(#[0-9a-fA-F]{6})\b/g)) vars[k] = v.toLowerCase();
    const scheme = /color-scheme:\s*(light|dark)/.exec(m[1]);
    if (scheme) vars["color-scheme"] = scheme[1];
  }
  // --live defaults to the accent (tokens.css).
  vars.live ??= vars.accent;
  return vars;
}

function rgb(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

function hue(hex: string): number {
  const [r, g, b] = rgb(hex).map((c) => c / 255);
  const max = Math.max(r, g, b);
  const d = max - Math.min(r, g, b);
  if (d === 0) return 0;
  const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return (h * 60 + 360) % 360;
}

function saturation(hex: string): number {
  const [r, g, b] = rgb(hex).map((c) => c / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  return max === min ? 0 : (max - min) / (1 - Math.abs(2 * l - 1));
}

const hueGap = (a: string, b: string) => {
  const d = Math.abs(hue(a) - hue(b));
  return Math.min(d, 360 - d);
};

const SURFACES = ["bg-0", "bg-1", "bg-2"] as const;
const STATES = ["live", "warn", "err", "ok", "violet"] as const;

describe("theme colours", () => {
  it.each(THEMES.map((t) => t.id))("%s: secondary text is readable on every surface", (id) => {
    const v = themeVars(id);
    for (const bg of [...SURFACES, "bg-3"]) {
      for (const fg of ["text-2", "steel"]) {
        expect(contrast(v[fg], v[bg]), `${fg} on ${bg}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  // The surfaces a bordered control sits on (bg-3 is the hover and pressed shade inside one).
  it.each(THEMES.map((t) => t.id))("%s: strong borders stand out from the surface", (id) => {
    const v = themeVars(id);
    for (const bg of SURFACES) {
      expect(contrast(v["border-strong"], v[bg]), `border-strong on ${bg}`).toBeGreaterThanOrEqual(3);
    }
  });

  it.each(THEMES.map((t) => t.id))("%s: Working, Needs you, Error, Ready and Interrupted differ in hue", (id) => {
    const v = themeVars(id);
    for (const a of STATES) {
      for (const b of STATES) {
        if (a < b) expect(hueGap(v[a], v[b]), `${a} / ${b}`).toBeGreaterThanOrEqual(45);
      }
    }
  });

  it.each(THEMES.map((t) => t.id))("%s: is marked light or dark as THEMES says", (id) => {
    const v = themeVars(id);
    expect(v["color-scheme"]).toBe(THEMES.find((t) => t.id === id)!.light ? "light" : "dark");
  });

  it("gives light themes an amber warn fill instead of the dark text brown", () => {
    for (const t of THEMES.filter((x) => x.light)) {
      const v = themeVars(t.id);
      expect(v["warn-solid"], t.id).toBeDefined();
      expect(contrast(v["warn-solid-fg"], v["warn-solid"]), t.id).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("draws Working in the live colour, not the accent", () => {
    expect(STATUS.working.colorVar).toBe("var(--live)");
    expect(STATUS.starting.colorVar).toBe("var(--live)");
  });

  it("keeps the first-paint script's light themes in step with THEMES", () => {
    const list = /\/\^\(([a-z|]+)\)\$\/\.test\(t\)/.exec(themeInit)?.[1].split("|").sort();
    expect(list).toEqual(THEMES.filter((t) => t.light).map((t) => t.id).sort());
  });

  it("has no light-theme selector lists left (data-scheme covers them)", () => {
    for (const css of [globalsCss, minimalTranscriptCss]) {
      expect(css).not.toMatch(/\[data-theme="(titanium|paper|lilac)"\][^{]*,/);
    }
  });
});

describe("account colours", () => {
  const gunmetal = themeVars("gunmetal");

  it("stay clear of the state hues, so an account dot never reads as a status", () => {
    for (const c of ACCOUNT_COLORS) {
      for (const s of STATES) expect(hueGap(c, gunmetal[s]), `${c} vs ${s}`).toBeGreaterThanOrEqual(20);
      // Not grey either: grey is Idle.
      expect(saturation(c), c).toBeGreaterThan(0.25);
    }
    expect(new Set(ACCOUNT_COLORS.map((c) => c.toLowerCase())).size).toBe(ACCOUNT_COLORS.length);
  });

  it("move a stored state colour to a swatch, in any case, and leave others alone", () => {
    for (const [old, swatch] of Object.entries(LEGACY_ACCOUNT_COLORS)) {
      expect(ACCOUNT_COLORS).toContain(swatch);
      expect(migrateAccountColor(old.toLowerCase())).toBe(swatch);
    }
    expect(migrateAccountColor("#D97757")).toBe("#D97757");
    expect(migrateAccountColor("#7b8fe0")).toBe("#7b8fe0");
  });

  it("match the backend's table (kvistcode-core db.rs)", () => {
    const table = /LEGACY_ACCOUNT_COLORS: \[\(&str, &str\); \d+\] = \[([\s\S]*?)\];/.exec(dbRs)?.[1] ?? "";
    const pairs = Object.fromEntries([...table.matchAll(/\("(#[0-9A-F]{6})", "(#[0-9A-F]{6})"\)/g)].map((m) => [m[1], m[2]]));
    expect(pairs).toEqual(LEGACY_ACCOUNT_COLORS);
  });
});
