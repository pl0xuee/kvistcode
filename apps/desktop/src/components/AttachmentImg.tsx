import { ImageOff } from "lucide-react";
import type { ImgHTMLAttributes, SyntheticEvent } from "react";
import { useAttachmentPicture } from "@/hooks/useAttachmentSrc";
import { attachmentSizeKey, GUESSED_SIZE, knownSize, pictureBox, rememberSize } from "@/lib/pictureSize";
import type { Attachment } from "@/lib/types";
import { cn } from "@/lib/utils";

/**
 * A picture from an attachment, inline or stored; a placeholder shows while it loads. `fit`: the picture is
 * drawn at most this many pixels tall, and its box is reserved (see lib/pictureSize): once its size is known
 * (it loaded once, here or before a restart) the placeholder and the picture keep exactly that box; before
 * that the placeholder has a screenshot's shape. `placeholder`: the size of the box shown when it fails
 * (and, without `fit`, while it loads).
 */
export function AttachmentImg({
  attachment,
  placeholder,
  fit,
  onLoad,
  style,
  ...img
}: { attachment: Attachment; placeholder?: string; fit?: number } & Omit<
  ImgHTMLAttributes<HTMLImageElement>,
  "src" | "alt"
>) {
  const { src, failed } = useAttachmentPicture(attachment);
  const key = fit ? attachmentSizeKey(attachment) : undefined;
  const size = knownSize(key);
  const box = fit ? pictureBox(size, fit) : undefined;
  if (failed) {
    return (
      <span
        role="img"
        aria-label={`${attachment.name} is no longer available`}
        title="Picture no longer available"
        className={cn("flex items-center justify-center bg-raised text-center text-caption text-muted", placeholder ?? "h-full w-full")}
      >
        <ImageOff className="h-4 w-4" aria-hidden />
      </span>
    );
  }
  if (!src) {
    return (
      <span
        className={cn("skeleton block", fit ? undefined : (placeholder ?? "h-full w-full"))}
        style={fit ? pictureBox(size ?? GUESSED_SIZE, fit) : undefined}
        aria-label={`Loading ${attachment.name}`}
      />
    );
  }
  return (
    <img
      src={src}
      alt={attachment.name}
      {...img}
      style={box ? { ...style, ...box } : style}
      onLoad={(e: SyntheticEvent<HTMLImageElement>) => {
        if (key) rememberSize(key, e.currentTarget.naturalWidth, e.currentTarget.naturalHeight);
        onLoad?.(e);
      }}
    />
  );
}
