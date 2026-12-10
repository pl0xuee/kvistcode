// Files the desktop app saves with a native dialog become browser downloads: a conversation
// export (the server renders it) and the diagnostics report.

import { browserCommand, callServer } from "../transport";

/** Hands `content` to the browser as a download named `fileName`. */
export function download(fileName: string, content: string, mimeType: string) {
  const url = URL.createObjectURL(new Blob([content], { type: mimeType }));
  const a = document.createElement("a");
  a.href = url;
  a.download = fileName;
  a.rel = "noopener";
  // Clicked without joining the page: the app's link guard (installNavigationGuard) catches every
  // <a href> click in the document and would cancel the download.
  a.click();
  // Revoked later: some browsers start reading the blob after click() returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

interface ExportFile {
  fileName: string;
  mimeType: string;
  content: string;
}

// Resolves with the file's name (the desktop app: its path; null when the dialog was cancelled).
browserCommand("export_agent", async (args) => {
  const f = await callServer<ExportFile>("export_agent", { agentId: args.agentId, format: args.format ?? null });
  download(f.fileName, f.content, f.mimeType);
  return f.fileName;
});

browserCommand("save_diagnostics", async () => {
  const report = await callServer<string>("diagnostics");
  const d = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
  const name = `kvistcode-diagnostics-${stamp}.txt`;
  download(name, report, "text/plain;charset=utf-8");
  return name;
});
