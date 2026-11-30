import type { CSSProperties } from "react";
import type { Attachment } from "./types";

/**
 * The natural size of every picture shown in a conversation, remembered so its box is reserved before the
 * picture has loaded (or decoded): the row keeps its height, and the list around it doesn't jump, when a
 * picture loads, when a virtualized row comes back on screen, and after a restart (kept in localStorage).
 */
export interface PictureSize {
  w: number;
  h: number;
}

const KEY = "kvistcode.pictureSizes";
/** Oldest entries go first past this many. */
const MAX = 2000;

let sizes: Map<string, PictureSize> | null = null;
let saveTimer: ReturnType<typeof setTimeout> | null = null;

function load(): Map<string, PictureSize> {
  if (sizes) return sizes;
  sizes = new Map();
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (Array.isArray(parsed)) {
      for (const e of parsed) {
        if (Array.isArray(e) && typeof e[0] === "string" && validSize(e[1], e[2]))
          sizes.set(e[0], { w: e[1], h: e[2] });
      }
    }
  } catch {
    /* a broken entry: start over */
  }
  return sizes;
}

function validSize(w: unknown, h: unknown): w is number {
  return typeof w === "number" && typeof h === "number" && w > 0 && h > 0 && Number.isFinite(w) && Number.isFinite(h);
}

function save() {
  if (saveTimer !== null || typeof localStorage === "undefined") return;
  saveTimer = setTimeout(() => {
    saveTimer = null;
    try {
      localStorage.setItem(KEY, JSON.stringify([...load()].map(([k, s]) => [k, s.w, s.h])));
    } catch {
      /* storage full or unavailable: sizes are only a hint */
    }
  }, 1000);
}

/** A stable key for an attachment's picture: its stored file (named after its hash), or its inline bytes. */
export function attachmentSizeKey(a: Attachment): string | undefined {
  if (a.path) return storedSizeKey(a.path);
  if (!a.data) return undefined;
  // Pictures of one type share their first bytes (the header): the length and the end tell them apart.
  return `d:${a.data.length}:${a.data.slice(0, 64)}:${a.data.slice(-64)}`;
}

/** The key for a stored picture (a file in the pictures folder, see `attachmentSizeKey`). */
export function storedSizeKey(path: string): string {
  return `p:${path}`;
}

/** A key for a picture file in an agent's folders (markdown images, image files a tool touched). */
export function fileSizeKey(agentId: string, path: string): string {
  return `f:${agentId}:${path}`;
}

export function knownSize(key: string | undefined): PictureSize | undefined {
  return key ? load().get(key) : undefined;
}

export function rememberSize(key: string | undefined, w: number, h: number) {
  if (!key || !validSize(w, h)) return;
  const map = load();
  const had = map.get(key);
  if (had && had.w === w && had.h === h) return;
  map.delete(key);
  map.set(key, { w, h });
  while (map.size > MAX) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
  save();
}

/**
 * Decodes a loaded picture once, off screen, and remembers its size under `key` before it is drawn: its
 * first appearance then takes its final box at once (no zero-height image growing into place), and the
 * decoded picture is warm when the row paints it. Never fails; without a DOM it does nothing.
 */
export async function measurePicture(key: string, src: string): Promise<void> {
  if (knownSize(key) || typeof Image === "undefined") return;
  const img = new Image();
  img.src = src;
  try {
    await img.decode();
  } catch {
    return;
  }
  rememberSize(key, img.naturalWidth, img.naturalHeight);
}

/** The shape a picture is guessed to have before it has ever loaded: most pictures in a chat are screenshots. */
export const GUESSED_SIZE: PictureSize = { w: 1600, h: 1000 };

/**
 * The box of a picture drawn at most `maxH` tall and never wider than its column (what `max-h-[…] w-auto
 * max-w-full` gives once it has loaded), so it can be reserved before the picture loads: on the picture, or on
 * its placeholder. The frame around it shrinks to fit (a flex item, or `inline-block`).
 */
export function pictureBox(size: PictureSize | undefined, maxH: number): CSSProperties | undefined {
  if (!size) return undefined;
  const w = Math.min(size.w, (maxH * size.w) / size.h);
  return {
    width: `${Math.round(w * 100) / 100}px`,
    maxWidth: "100%",
    height: "auto",
    aspectRatio: `${size.w} / ${size.h}`,
  };
}

/**
 * How tall a row of pictures drawn at most `maxH` tall is likely to be (the tallest of them, wrapping
 * ignored), for the conversation's first guess at a row's height before it is measured: a guess that is
 * off moves what you are reading when the row comes on screen above it.
 */
export function picturesHeight(pictures: Attachment[] | undefined, maxH: number): number {
  let tallest = 0;
  for (const a of pictures ?? []) {
    const size = knownSize(attachmentSizeKey(a)) ?? GUESSED_SIZE;
    tallest = Math.max(tallest, Math.min(maxH, size.h));
  }
  return tallest;
}

/** How many markdown pictures (`![alt](path)`) a message holds. */
export function markdownPictureCount(text: string): number {
  return text.match(/!\[[^\]\n]*\]\([^)\n]+\)/g)?.length ?? 0;
}

/**
 * The frame around a picture in the conversation (a button that opens it full size). No scale on hover:
 * scaling a big picture re-rasterizes it (a blurry, jittery frame in WebKit), so hover brightens the border.
 */
export const PICTURE_FRAME =
  "min-w-0 max-w-full overflow-hidden rounded-xl border border-line-strong bg-base transition-colors duration-150 hover:border-steel/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/60";

/** Tests only: forget every remembered size. */
export function resetPictureSizesForTests() {
  sizes = new Map();
  if (saveTimer !== null) clearTimeout(saveTimer);
  saveTimer = null;
}
