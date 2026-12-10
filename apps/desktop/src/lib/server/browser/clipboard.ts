// Pictures from the clipboard for the composer. A paste event already carries them in most
// browsers (useAttachments reads those itself); this is its fallback when the event had none,
// through the async clipboard (https or localhost; the browser may ask first).

import { filesToAttachments } from "@/lib/attachments";
import { browserCommand } from "../transport";

browserCommand("read_clipboard_images", async () => {
  if (typeof navigator === "undefined" || !navigator.clipboard?.read) return { attachments: [], problems: [] };
  let items: ClipboardItems;
  try {
    items = await navigator.clipboard.read();
  } catch {
    // Refused, or nothing readable: the paste simply does nothing, as in the desktop app.
    return { attachments: [], problems: [] };
  }
  const files: File[] = [];
  for (const item of items) {
    const type = item.types.find((t) => t.startsWith("image/"));
    if (!type) continue;
    const blob = await item.getType(type);
    files.push(new File([blob], `pasted-image-${files.length + 1}.${type.slice("image/".length).split("+")[0]}`, { type }));
  }
  return filesToAttachments(files, 0);
});
