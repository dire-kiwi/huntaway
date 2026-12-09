import { clsx } from "clsx"
import { Inbox, Kanban } from "lucide-react"
import type { LayoutMode } from "../../../state/prefs"

/**
 * The top-level switch between the thread-first inbox sidebar and the kanban board view (HE-160).
 * Shown at the top of the sidebar in both modes so switching is always one click away.
 */
export function LayoutModeToggle({
  mode,
  onChange,
  inboxCount,
  attentionCount,
}: {
  mode: LayoutMode
  onChange: (next: LayoutMode) => void
  inboxCount: number
  attentionCount: number
}) {
  return (
    <div role="group" aria-label="Workspace view" className="grid grid-cols-2 gap-0.5 rounded-lg border border-line bg-bg/60 p-0.5">
      <button
        type="button"
        aria-pressed={mode === "threads"}
        title="Thread-first inbox sidebar"
        onClick={() => onChange("threads")}
        className={clsx(
          "flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors",
          mode === "threads" ? "bg-raised text-fg shadow-xs" : "text-muted hover:text-fg",
        )}
      >
        <Inbox size={13} className="shrink-0" />
        <span>Threads</span>
        {inboxCount > 0 && (
          <span
            className={clsx(
              "rounded-full px-1.5 py-0.5 text-[10px] leading-none font-semibold tabular-nums",
              attentionCount > 0 ? "bg-st-attention/20 text-amber-300" : mode === "threads" ? "bg-white/10 text-fg" : "bg-white/[0.06] text-muted",
            )}
          >
            {inboxCount}
          </span>
        )}
      </button>
      <button
        type="button"
        aria-pressed={mode === "kanban"}
        title="Kanban board view"
        onClick={() => onChange("kanban")}
        className={clsx(
          "flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors",
          mode === "kanban" ? "bg-raised text-fg shadow-xs" : "text-muted hover:text-fg",
        )}
      >
        <Kanban size={13} className="shrink-0" />
        <span>Kanban</span>
      </button>
    </div>
  )
}
