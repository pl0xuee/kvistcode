// The desktop window's title and tray count, for a browser tab: the tab's title and a count on its
// icon. (Interface zoom is the browser's own: CSS zoom throws popovers off.)

import { badgeText } from "../alerts";
import { browserCommand } from "../transport";

browserCommand("set_window_title", (args) => {
  if (typeof args.title === "string") document.title = args.title;
});

// A tab is never started with `kvistcode --voice-assistant`.
browserCommand("take_pending_voice_assistant", () => false);

let plainIcon: string | null = null;
let iconImage: Promise<HTMLImageElement | null> | null = null;
let drawn = "";

function iconLink(): HTMLLinkElement | null {
  return document.querySelector<HTMLLinkElement>('link[rel~="icon"]');
}

function loadIcon(src: string): Promise<HTMLImageElement | null> {
  iconImage ??= new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => resolve(null);
    img.src = src;
  });
  return iconImage;
}

/** The tab's icon with the number of agents that need you on it (the tray's count in the desktop app). */
async function badge(count: number) {
  const link = iconLink();
  if (!link) return;
  plainIcon ??= link.href;
  const text = badgeText(count);
  if (text === drawn) return;
  drawn = text;
  if (!text) {
    link.href = plainIcon;
    return;
  }
  const img = await loadIcon(plainIcon);
  if (drawn !== text) return; // a newer count came in meanwhile
  const size = 64;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const g = canvas.getContext("2d");
  if (!g) return;
  if (img) g.drawImage(img, 0, 0, size, size);
  const r = text.length > 1 ? 21 : 18;
  g.fillStyle = "#e5484d";
  g.beginPath();
  g.arc(size - r, r, r, 0, Math.PI * 2);
  g.fill();
  g.fillStyle = "#ffffff";
  g.font = `bold ${text.length > 1 ? 24 : 30}px system-ui, sans-serif`;
  g.textAlign = "center";
  g.textBaseline = "middle";
  g.fillText(text, size - r, r + 2);
  link.href = canvas.toDataURL("image/png");
}

browserCommand("set_needs_you_count", (args) => {
  const n = typeof args.count === "number" && Number.isFinite(args.count) ? Math.max(0, Math.floor(args.count)) : 0;
  void badge(n);
});
