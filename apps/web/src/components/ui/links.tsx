import { clsx } from "clsx"
import { Check, CircleX, GitBranch, GitPullRequest } from "lucide-react"
import { useEffect, useState } from "react"
import { failedChecks, type HostTask as Task } from "@huntaway/client"
import { after } from "../../state/timers"
import { usePreviewUp } from "./preview"

export const showsPreview = (t: Task) => t.status === "in_review" && !!t.preview_url

export function PreviewDot({ url, host, label, className }: { url: string; host: string; label?: boolean | undefined; className?: string | undefined }) {
  const up = usePreviewUp(url, host)
  return (
    <a
      href={url}
      target="_blank"
      rel="noreferrer"
      onClick={(e) => e.stopPropagation()}
      title={up ? `Preview is up: ${url}` : `Preview isn't running yet: ${url}`}
      className={clsx("inline-flex shrink-0 items-center gap-1 hover:text-fg", className)}
    >
      <span className={clsx("inline-block h-2 w-2 rounded-full", up ? "bg-emerald-400" : "bg-amber-400")} />
      {label && <span>preview</span>}
    </a>
  )
}

export function copyText(text: string) {
  if (navigator.clipboard && window.isSecureContext) {
    navigator.clipboard.writeText(text).catch(() => {})
    return
  }
  const ta = document.createElement("textarea")
  ta.value = text
  ta.style.cssText = "position:fixed;opacity:0"
  const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
  document.body.appendChild(ta)
  ta.select()
  try {
    document.execCommand("copy")
  } catch {
    /* ignore */
  }
  ta.remove()
  focused?.focus()
}

export function BranchIcon({ branch, className }: { branch: string; className?: string | undefined }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => (copied ? after("1.2 seconds", () => setCopied(false)) : undefined), [copied])
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation()
        copyText(branch)
        setCopied(true)
      }}
      title={copied ? `Copied ${branch}` : `${branch} (click to copy)`}
      className={clsx("inline-flex shrink-0 items-center hover:text-fg", copied ? "text-st-done" : className)}
    >
      {copied ? <Check size={11} /> : <GitBranch size={11} />}
    </button>
  )
}

export const prLabel = (url: string) => {
  const n = url.match(/\/pull\/(\d+)/)?.[1]
  return n ? `#${n}` : url
}

export function PrIcon({ url, label, className }: { url: string; label?: boolean | undefined; className?: string | undefined }) {
  return (
    <a
      href={url}
      target="_blank"
      rel="noreferrer"
      onClick={(e) => e.stopPropagation()}
      title={`Pull request ${prLabel(url)}: ${url}`}
      className={clsx("inline-flex shrink-0 items-center gap-1 hover:text-fg", className)}
    >
      <GitPullRequest size={11} />
      {label && <span>{prLabel(url)}</span>}
    </a>
  )
}

export function ChecksMark({ task, className }: { task: Task; className?: string | undefined }) {
  const c = failedChecks(task)
  if (!c) return null
  const n = c.failed.length + c.more_failed
  const names = c.failed.map((f) => f.name).join(", ") + (c.more_failed ? ` and ${c.more_failed} more` : "")
  return (
    <span
      title={`${n} check${n === 1 ? "" : "s"} failed on ${prLabel(c.url)}: ${names}`}
      className={clsx("inline-flex shrink-0 items-center text-red-400", className)}
    >
      <CircleX size={11} />
    </span>
  )
}
