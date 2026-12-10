import { FolderOpen, Music, RotateCcw } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/misc";
import { Tooltip } from "@/components/ui/tooltip";
import { isTauri } from "@/lib/api";
import { host } from "@/lib/host";
import { forgetCustomSound } from "@/lib/server/browser/sounds";
import { callServer } from "@/lib/server/transport";
import type { AttentionReason } from "@/lib/types";
import { basename, errorMessage } from "@/lib/utils";

const AUDIO_EXTENSIONS = ["wav", "ogg", "mp3", "flac"];

/** Native audio file picker; prompts for a path in the browser mock. */
async function pickAudioFile(): Promise<string | null> {
  if (!isTauri()) {
    const v =
      host === "server"
        ? window.prompt("Sound file on the server (full path)", "")
        : window.prompt("Sound file (browser mock)", "/home/sam/Music/chime.wav");
    return v?.trim() || null;
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const res = await open({ multiple: false, filters: [{ name: "Audio", extensions: AUDIO_EXTENSIONS }] });
  return typeof res === "string" ? res : null;
}

/** Largest sound file the server takes (it checks too). */
const MAX_SOUND_BYTES = 10 * 1024 * 1024;

/** A file from this computer, chosen in the browser's file dialog; null when cancelled. */
function pickLocalFile(): Promise<File | null> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = `${AUDIO_EXTENSIONS.map((e) => `.${e}`).join(",")},audio/*`;
    input.addEventListener("change", () => resolve(input.files?.[0] ?? null), { once: true });
    input.addEventListener("cancel", () => resolve(null), { once: true });
    input.click();
  });
}

function base64(bytes: ArrayBuffer): string {
  const u8 = new Uint8Array(bytes);
  let bin = "";
  for (let i = 0; i < u8.length; i += 0x8000) bin += String.fromCharCode(...u8.subarray(i, i + 0x8000));
  return btoa(bin);
}

/**
 * Served by kvistcode-server: the sound is a file on this computer, so it is uploaded and kept on
 * the server (in its data folder). Resolves with its path there; null when cancelled.
 */
async function uploadAudioFile(reason: AttentionReason): Promise<string | null> {
  const file = await pickLocalFile();
  if (!file) return null;
  const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
  if (!AUDIO_EXTENSIONS.includes(ext)) throw new Error("Choose a .wav, .ogg, .mp3 or .flac file.");
  if (file.size > MAX_SOUND_BYTES) throw new Error("That file is too big for a sound (10 MB at most).");
  const path = await callServer<string>("upload_sound", { reason, data: base64(await file.arrayBuffer()) });
  forgetCustomSound(reason);
  return path;
}

/** Shows which sound an event uses and lets the user swap in their own file. */
export function CustomSoundLine({
  path,
  disabled,
  eventLabel,
  reason,
  onChange,
}: {
  path: string | null;
  disabled?: boolean;
  eventLabel: string;
  /** Which alert the sound is for (the server keeps one uploaded file per alert). */
  reason?: AttentionReason;
  onChange: (path: string | null) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);

  const run = async (next: () => Promise<string | null | undefined>) => {
    setBusy(true);
    try {
      const value = await next();
      if (value !== undefined) await onChange(value);
    } catch (e) {
      toast.error("Couldn't change the sound", { description: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };

  const choose = () =>
    run(async () => {
      if (host === "server" && reason) return (await uploadAudioFile(reason)) ?? undefined;
      const p = await pickAudioFile();
      if (!p) return undefined;
      const ext = p.split(".").pop()?.toLowerCase() ?? "";
      if (!AUDIO_EXTENSIONS.includes(ext)) throw new Error("Choose a .wav, .ogg, .mp3 or .flac file.");
      return p;
    });

  return (
    <span className="mt-2 flex min-w-0 flex-wrap items-center gap-1.5">
      <span className="flex min-w-0 items-center gap-1.5 rounded-md border border-line bg-base/50 px-2 py-0.5 text-meta">
        <Music className="h-3 w-3 shrink-0 text-steel" />
        {path ? (
          <Tooltip content={path}>
            <span className="selectable min-w-0 max-w-[220px] truncate font-mono text-micro text-fg/90">
              {basename(path)}
            </span>
          </Tooltip>
        ) : (
          <span className="text-muted">Kvistcode sound</span>
        )}
      </span>
      <Button
        size="xs"
        variant="ghost"
        disabled={disabled || busy}
        onClick={() => void choose()}
        aria-label={`Choose a sound file for ${eventLabel}`}
      >
        {busy ? <Spinner className="h-3 w-3" /> : <FolderOpen className="!h-3 !w-3" />}
        {host === "server" ? "Upload file…" : "Choose file…"}
      </Button>
      {path && (
        <Button
          size="xs"
          variant="ghost"
          disabled={disabled || busy}
          onClick={() => void run(async () => null)}
          aria-label={`Reset ${eventLabel} to Kvistcode sound`}
        >
          <RotateCcw className="!h-3 !w-3" />
          Reset to Kvistcode sound
        </Button>
      )}
    </span>
  );
}
