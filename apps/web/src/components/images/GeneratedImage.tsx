// HE-148: a generated image (docs/plan/09-frontend.md, Generated images): its file is an attachment, read once and shown
// from an object URL; a click shows it at full size with its prompt.
import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { ImageOff, Loader2 } from "lucide-react"
import { useState } from "react"
import { attachmentUrlAtom } from "../task/attachmentFiles"
import { Lightbox } from "../task/Attachments"
import { resultError, resultValue } from "../ui"

export function GeneratedImage({
  hostId,
  file,
  title,
  prompt,
  className,
  fit = "cover",
}: {
  hostId: string
  file: { readonly id: string; readonly name: string }
  title: string
  prompt?: string | undefined
  className?: string | undefined
  /** `cover` fills the box (a thumbnail); `natural` is as wide as the image is at the box's height. */
  fit?: "cover" | "natural" | undefined
}) {
  const result = useAtomValue(attachmentUrlAtom(hostId, file))
  const url = resultValue(result)
  const [open, setOpen] = useState(false)
  if (resultError(result) !== null)
    return (
      <div
        title={`${title} (unavailable)`}
        className={clsx("flex items-center justify-center rounded-md border border-dashed border-line text-faint", className)}
      >
        <ImageOff size={16} aria-label={`${title} (unavailable)`} />
      </div>
    )
  return (
    <>
      <button
        type="button"
        onClick={() => url && setOpen(true)}
        title={title}
        aria-label={`Open ${title}`}
        className={clsx("block overflow-hidden rounded-md border border-line bg-panel hover:border-line-strong", className)}
      >
        {url ? (
          <img src={url} alt={title} className={fit === "cover" ? "h-full w-full object-cover" : "h-full max-w-full object-contain"} />
        ) : (
          <Loader2 size={13} className="m-auto animate-spin text-faint" />
        )}
      </button>
      {open && url && <Lightbox url={url} name={file.name} note={prompt} onClose={() => setOpen(false)} />}
    </>
  )
}
