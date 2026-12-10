import { clsx } from "clsx"
import { Bell, BellRing, Check, CircleAlert, Hourglass, MonitorPlay, RotateCcw, Star } from "lucide-react"
import { memo, type KeyboardEvent, type MouseEvent } from "react"
import { agentWaiting, backgroundIdle, isSettled, keyPrefix, unreadInReview, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import { isDue, reminderLabel } from "../../ui/reminders"
import { AgentIcon } from "../../ui/AgentIcon"
import { ActivityTime, BranchIcon, ChecksMark, PrIcon, ResolutionBadge, RunningDot, StatusIcon, WaitReason } from "../../ui"
import { ReviewBadge } from "../../task/Review"

const stop = (e: MouseEvent, fn: () => void) => {
  e.stopPropagation()
  fn()
}

export const ThreadInboxItem = memo(function ThreadInboxItem({
  task,
  project,
  active,
  showProject,
  now,
  compact,
  onSelect,
  onSettle,
  onStar,
  onSnooze,
  onContextMenu,
}: {
  task: Task
  project?: Project | undefined
  active: boolean
  showProject: boolean
  now: number
  compact?: boolean | undefined
  onSelect: (task: Task) => void
  onSettle: (task: Task) => void
  onStar: (task: Task) => void
  onSnooze: (task: Task) => void
  onContextMenu: (e: MouseEvent, task: Task) => void
}) {
  const settled = isSettled(task)
  const unread = unreadInReview(task)
  const attention = task.status === "needs_attention"
  const wait = agentWaiting(task)
  const idle = backgroundIdle(task)
  const due = isDue(task, now)
  const key = `${keyPrefix(task, project)}-${task.number}`
  const todoTotal = task.todos.length
  const todoDone = todoTotal > 0 ? task.todos.filter((t) => t.status === "completed").length : 0

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return
    e.preventDefault()
    onSelect(task)
  }

  return (
    <div
      role="button"
      tabIndex={0}
      aria-current={active ? "page" : undefined}
      data-thread-id={task.id}
      onClick={() => onSelect(task)}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => onContextMenu(e, task)}
      className={clsx(
        "group relative cursor-pointer rounded-lg border px-2.5 transition-colors outline-none focus-visible:ring-1 focus-visible:ring-accent",
        compact ? "py-1.5" : "py-2",
        active
          ? "border-accent/55 bg-raised shadow-[inset_2px_0_0_var(--color-accent)]"
          : settled
            ? "border-transparent bg-transparent hover:border-line/70 hover:bg-white/[0.03]"
            : attention
              ? "border-st-attention/40 bg-st-attention/[0.04] hover:border-st-attention/60 hover:bg-st-attention/[0.08]"
              : unread
                ? "border-st-review/55 bg-st-review/[0.07] hover:border-st-review/75 hover:bg-st-review/[0.11]"
                : "border-line/70 bg-panel-2/70 hover:border-line-strong hover:bg-raised",
      )}
    >
      {/* Row 1: status, key, project, state/time, and hover quick actions */}
      <div className="relative flex items-center gap-1.5 text-[11px] text-faint">
        <span className="relative flex shrink-0 items-center">
          <StatusIcon status={task.status} size={12} />
          {unread && (
            <span
              role="img"
              aria-label="New in review"
              title="New in review: not opened since it came here"
              className="absolute -top-0.5 -right-0.5 h-1.5 w-1.5 rounded-full bg-st-review"
            />
          )}
        </span>
        <AgentIcon task={task} size={11} />
        <span className="shrink-0 font-mono text-[10.5px]">{key}</span>
        {showProject && project && (
          <span className="min-w-0 truncate text-[10.5px] text-faint/90" title={project.name}>
            · {project.name}
          </span>
        )}
        {task.starred && !settled && <Star size={10} className="shrink-0 text-amber-300" fill="currentColor" aria-label="Pinned" />}

        {/* Right-hand live state & time (fades out on hover to reveal quick actions) */}
        <span className="ml-auto flex shrink-0 items-center gap-1.5 tabular-nums transition-opacity group-hover:opacity-0 group-focus-within:opacity-0 touch:hidden">
          {attention && <CircleAlert size={11} className="text-st-attention" />}
          {!attention &&
            task.running &&
            (wait ? <Hourglass size={11} className="text-muted" /> : idle ? <MonitorPlay size={11} className="text-muted" /> : <RunningDot />)}
          {task.remind_at && (
            <span className={clsx("flex items-center gap-0.5 text-[10.5px]", due ? "text-amber-300" : "text-faint")}>
              {due ? <BellRing size={10} /> : <Bell size={10} />}
              {reminderLabel(task.remind_at, now)}
            </span>
          )}
          <ActivityTime task={task} />
        </span>

        {/* Hover quick actions */}
        <div
          className={clsx(
            "pointer-events-none absolute top-1/2 right-0 flex -translate-y-1/2 items-center gap-0.5 rounded-md pl-2 opacity-0 transition-opacity group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100 touch:pointer-events-auto touch:static touch:ml-auto touch:translate-y-0 touch:opacity-100",
            active ? "bg-raised" : "bg-panel-2/95 group-hover:bg-raised",
          )}
        >
          {!settled && (
            <button
              type="button"
              title={task.starred ? "Unpin" : "Pin to top"}
              aria-label={task.starred ? `Unpin ${task.title}` : `Pin ${task.title}`}
              onClick={(e) => stop(e, () => onStar(task))}
              className={clsx(
                "flex h-5 w-5 items-center justify-center rounded text-faint hover:bg-white/10 hover:text-fg",
                task.starred && "text-amber-300 hover:text-amber-200",
              )}
            >
              <Star size={11} fill={task.starred ? "currentColor" : "none"} />
            </button>
          )}
          {!settled && (
            <button
              type="button"
              title="Snooze / set reminder"
              aria-label={`Snooze ${task.title}`}
              onClick={(e) => stop(e, () => onSnooze(task))}
              className={clsx(
                "flex h-5 w-5 items-center justify-center rounded text-faint hover:bg-white/10 hover:text-fg",
                task.remind_at && "text-amber-300",
              )}
            >
              <Bell size={11} />
            </button>
          )}
          <button
            type="button"
            title={settled ? "Move back to inbox" : "Settle thread (leaves kanban status unchanged)"}
            aria-label={settled ? `Unsettle ${task.title}` : `Settle ${task.title}`}
            onClick={(e) => stop(e, () => onSettle(task))}
            className={clsx(
              "flex h-5 items-center gap-0.5 rounded px-1.5 text-[10.5px] font-medium transition-colors",
              settled ? "text-muted hover:bg-white/10 hover:text-fg" : "bg-st-done/15 text-st-done hover:bg-st-done/25",
            )}
          >
            {settled ? <RotateCcw size={10} /> : <Check size={11} />}
            <span>{settled ? "Restore" : "Settle"}</span>
          </button>
        </div>
      </div>

      {/* Row 2: Thread title */}
      <div
        className={clsx(
          "mt-1 text-[12.5px] leading-snug",
          compact ? "truncate" : "line-clamp-2",
          settled || (task.status === "done" && task.resolution === "wont_fix")
            ? "text-muted"
            : active || unread || attention
              ? "font-medium text-fg"
              : "text-fg/95",
        )}
      >
        {task.title}
      </div>

      {/* Row 3: Contextual details for active cards */}
      {!compact && (
        <>
          {attention && task.attention_reason && (
            <div className="mt-1.5 line-clamp-2 rounded bg-st-attention/[0.09] px-1.5 py-1 text-[11px] leading-snug text-amber-200/90">
              {task.attention_reason}
            </div>
          )}
          {!attention && wait && <WaitReason wait={wait} className="mt-1 line-clamp-1 text-[11px] text-muted" />}
          {(task.pr_url || task.branch || todoTotal > 0 || task.review || (task.status === "done" && task.resolution)) && (
            <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[10.5px] text-faint">
              <ResolutionBadge task={task} />
              <ReviewBadge task={task} compact />
              {todoTotal > 0 && (
                <span title={`${todoDone} of ${todoTotal} todos completed`} className="tabular-nums">
                  ✓ {todoDone}/{todoTotal}
                </span>
              )}
              {task.pr_url && <PrIcon url={task.pr_url} className="text-muted" />}
              <ChecksMark task={task} />
              {task.branch && <BranchIcon branch={task.branch} className={task.worktree_state === "ready" ? "text-muted" : ""} />}
            </div>
          )}
        </>
      )}
    </div>
  )
})
