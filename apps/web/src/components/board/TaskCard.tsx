import { clsx } from "clsx"
import { Boxes, Clock, Ellipsis, Folder, GitMerge, Hourglass, ShieldQuestionMark } from "lucide-react"
import { memo, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react"
import {
  agentWaiting,
  isScratch,
  keyPrefix,
  limitQueued,
  mergeAwaitsApproval,
  mergeQueued,
  rejoinsMerge,
  taskLabels,
  unreadInReview,
  type HostProject as Project,
  type HostTask as Task,
} from "@huntaway/client"
import type { Todo as TaskTodo } from "@huntaway/contracts"
import { useNarrow, useTouch } from "../../narrow"
import { inGroupTaskGroup } from "../../projectGroups"
import { useSelectable } from "../../selection"
import { useBoard } from "../../state/board"
import { openTask, usePanelOpen } from "../../state/route"
import { isGroupTask, type State } from "../boardHelpers"
import { TaskTypeBadge } from "../task/documentInfo"
import { ExternalLinkIcon } from "../task/ExternalLinks"
import { ModelFallbackBadge } from "../task/ModelFallback"
import { TaskMarks } from "../task/Reminders"
import { ReviewBadge } from "../task/Review"
import {
  ActivityTime,
  BranchIcon,
  CARD_BADGE,
  CardState,
  ChecksMark,
  cost,
  PreviewDot,
  PrIcon,
  ProgressCount,
  ResolutionBadge,
  RunState,
  showsPreview,
  StatusIcon,
  useClock,
  WaitReason,
  Wide,
} from "../ui"
import { AgentIcon } from "../ui/AgentIcon"
import { resetsIn, resetTime } from "../ui/usageConfigs"
import { withKeys } from "./ConfirmTodos"
import { DependencyBadge } from "./Dependencies"
import { FanoutBadge } from "./Fanout"
import { IncomingBadge, MergesIntoBadge } from "./MergesInto"
import { MergeWorkMark } from "./MergeWork"
import { SetBadge } from "./Sets"
import { useSetWait } from "./SetWait"
import { LevelsBadge, StackedOnBadge, useStackWait } from "./StackedOn"

export type Progress = { done: number; total: number }

const createdProgress = (() => {
  let tasks: Readonly<Record<string, Task>> | undefined
  let projects: ReadonlyArray<Project> | undefined
  let last: Record<string, Progress> = {}
  return (s: State) => {
    if (s.tasks === tasks && s.projects === projects) return last
    tasks = s.tasks
    projects = s.projects
    const next: Record<string, Progress> = {}
    for (const t of Object.values(tasks)) {
      if (t.kind !== "task" || !t.created_by) continue
      const creator = tasks[t.created_by]
      if (!creator || !(isGroupTask(creator) ? inGroupTaskGroup(t, creator, projects) : taskLabels(creator).includes("plan"))) continue
      const p = (next[t.created_by] ??= { done: 0, total: 0 })
      p.total++
      if (t.status === "done") p.done++
    }
    let same = Object.keys(next).length === Object.keys(last).length
    for (const [id, p] of Object.entries(next)) {
      const before = last[id]
      if (before && before.done === p.done && before.total === p.total) next[id] = before
      else same = false
    }
    if (!same) last = next
    return last
  }
})()

export const useCreatedProgress = (): Record<string, Progress> => useBoard(createdProgress)

export function GroupTaskBadge({ progress, compact }: { progress?: Progress | undefined; compact?: boolean | undefined }) {
  return (
    <span
      className={compact ? clsx(CARD_BADGE, "text-accent") : "flex items-center gap-1 text-accent"}
      title={`Group task: plans the work of the group's projects and creates their tasks${compact && progress?.total ? ` (${progress.done} of ${progress.total} done)` : ""}`}
    >
      <Folder size={11} />{" "}
      {compact ? (
        progress?.total ? (
          <ProgressCount progress={progress} />
        ) : (
          <Wide>group task</Wide>
        )
      ) : progress?.total ? (
        `${progress.done}/${progress.total} done`
      ) : (
        "group task"
      )}
    </span>
  )
}

function TaskBadges({
  task,
  project,
  progress,
  compact,
}: {
  task: Task
  project?: Project | undefined
  progress?: Progress | undefined
  compact?: boolean | undefined
}) {
  const badge = compact ? clsx(CARD_BADGE, "text-muted") : "flex items-center gap-1 text-muted"
  const words = (text: string) => (compact ? <Wide>{text}</Wide> : text)
  const stackWait = useStackWait(task, project)
  const setWait = useSetWait(task)
  const ownProgress = isGroupTask(task) ? undefined : progress
  return (
    <>
      {isGroupTask(task) && <GroupTaskBadge progress={progress} compact={compact} />}
      {isScratch(task) && <TaskTypeBadge type="scratch" compact={compact} />}
      {taskLabels(task).map((l) => (
        <TaskTypeBadge key={l} type={l} progress={l === "plan" ? ownProgress : undefined} compact={compact} />
      ))}
      {setWait && (
        <span className={badge} title={setWait}>
          <Boxes size={11} /> {words("waits for its set")}
        </span>
      )}
      {mergeQueued(task) && !stackWait && !setWait && (
        <span className={badge} title="Queued to merge: waits for the merge in progress in this project">
          <Clock size={11} /> {words("queued to merge")}
        </span>
      )}
      {mergeAwaitsApproval(task) && (
        <span className={badge} title="The merge waits for your approval: its agent summarizes what will be merged, then you approve or deny it in its thread">
          <ShieldQuestionMark size={11} /> {words("merge needs approval")}
        </span>
      )}
      {rejoinsMerge(task) && (
        <span className={badge} title="Stepped out of the merge queue to make changes: rejoins it when its agent is done">
          <GitMerge size={11} /> {words("rejoins merge queue")}
        </span>
      )}
      {limitQueued(task) && task.limit_reset_at && <LimitBadge at={task.limit_reset_at} className={badge} words={words} />}
      <ModelFallbackBadge task={task} className={compact ? CARD_BADGE : "flex items-center gap-1"} />
      <DependencyBadge task={task} project={project} compact={compact} />
      <MergesIntoBadge task={task} project={project} compact={compact} />
      <IncomingBadge task={task} project={project} compact={compact} />
      <StackedOnBadge task={task} project={project} compact={compact} />
      <LevelsBadge task={task} project={project} compact={compact} />
      {task.fanout_id && <FanoutBadge task={task} />}
      <SetBadge task={task} compact={compact} />
      <ReviewBadge task={task} compact={compact} />
    </>
  )
}

export type OnMenu = (e: MouseEvent, task: Task, move?: boolean) => void
const menuHandler = (task: Task, onMenu?: OnMenu) => onMenu && ((e: MouseEvent) => onMenu(e, task))
const dragTask = (task: Task) => (e: DragEvent) => {
  e.dataTransfer.setData("text/task-id", task.id)
  e.dataTransfer.effectAllowed = "move"
}

function MoveButton({ task, onMenu, className }: { task: Task; onMenu?: OnMenu | undefined; className?: string | undefined }) {
  const narrow = useNarrow()
  const touch = useTouch()
  if (!onMenu || !(narrow || touch)) return null
  return (
    <button
      title="Move to…"
      aria-label={`Move ${task.title} to…`}
      aria-haspopup="menu"
      className={clsx("flex shrink-0 items-center justify-center rounded-md text-faint hover:bg-white/5 hover:text-fg", className)}
      onClick={(e) => {
        e.stopPropagation()
        onMenu(e, task, true)
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <Ellipsis size={16} />
    </button>
  )
}

const opensTask = (task: Task, open: boolean) => ({
  role: "button",
  tabIndex: 0,
  "aria-current": open || undefined,
  onClick: () => openTask(task.id),
  onKeyDown: (e: KeyboardEvent) => {
    if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return
    e.preventDefault()
    openTask(task.id)
  },
})

function LimitBadge({ at, className, words }: { at: string; className: string; words: (text: string) => ReactNode }) {
  const now = useClock(1000)
  return (
    <span className={className} title={`Waiting for its config's usage limit to reset (${resetTime(at)}); its agent carries on then`}>
      <Hourglass size={11} /> {words("usage resets")} {resetsIn(at, now)}
    </span>
  )
}

function CardTodos({ todos }: { todos: ReadonlyArray<TaskTodo> }) {
  const more = todos.length - 5
  return (
    <ul className="mt-2 space-y-0.5 text-[12px] leading-snug" aria-label="Todo list">
      {withKeys(todos.slice(0, 5)).map(({ item: t, key }) => (
        <li
          key={key}
          className={clsx("flex gap-1.5", t.status === "completed" ? "text-faint line-through" : t.status === "in_progress" ? "text-fg" : "text-muted")}
        >
          <span className="shrink-0">{t.status === "completed" ? "✓" : t.status === "in_progress" ? "◐" : "○"}</span>
          <span className="truncate">{t.text}</span>
        </li>
      ))}
      {more > 0 && (
        <li className="text-faint">
          ({more} more item{more === 1 ? "" : "s"})
        </li>
      )}
    </ul>
  )
}

function NewInReview({ task, className }: { task: Task; className?: string | undefined }) {
  return unreadInReview(task) ? (
    <span
      role="img"
      aria-label="New in review"
      title="New in review: not opened since it came here"
      className={clsx("h-2 w-2 shrink-0 rounded-full bg-st-review", className)}
    />
  ) : null
}

function TaskArtifacts({ task }: { task: Task }) {
  return (
    <>
      {showsPreview(task) && task.preview_url && <PreviewDot url={task.preview_url} host={task.host_id} label />}
      {task.branch && <BranchIcon branch={task.branch} className={task.worktree_state === "ready" ? "text-muted" : ""} />}
      {task.pr_url && <PrIcon url={task.pr_url} className="text-muted" />}
      <ChecksMark task={task} />
      <MergeWorkMark task={task} />
      {task.external_links.map((l) => (
        <ExternalLinkIcon key={l.id} link={l} />
      ))}
    </>
  )
}

export const TaskCard = memo(function TaskCard({
  task,
  project,
  progress,
  draggable = true,
  onMenu,
}: {
  task: Task
  project?: Project | undefined
  progress?: Progress | undefined
  draggable?: boolean | undefined
  onMenu?: OnMenu | undefined
}) {
  const open = usePanelOpen(task.id)
  const wait = agentWaiting(task)
  const selectable = useSelectable(task.id)
  return (
    <div
      draggable={draggable}
      onDragStart={dragTask(task)}
      {...opensTask(task, open)}
      onContextMenu={menuHandler(task, onMenu)}
      {...selectable}
      className={clsx(
        "group @container relative cursor-pointer overflow-hidden rounded-lg border bg-panel-2 p-3 transition-colors outline-none hover:border-line-strong hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent",
        task.status === "needs_attention"
          ? "border-st-attention/35"
          : unreadInReview(task)
            ? "border-st-review/80 bg-st-review/[0.1]"
            : task.review?.state === "running"
              ? "border-st-review/40"
              : "border-line",
        open && "bg-raised ring-1 ring-accent/60",
      )}
    >
      <div className="mb-1 flex items-center gap-2 text-[11px] text-faint">
        <span className="flex shrink-0 items-center gap-1 font-mono">
          <NewInReview task={task} />
          <AgentIcon task={task} size={11} />
          {keyPrefix(task, project)}-{task.number}
        </span>
        <div className="flex min-w-0 items-center gap-2 overflow-hidden">
          <TaskBadges task={task} project={project} progress={progress} compact />
          <TaskMarks task={task} compact />
        </div>
        <CardState task={task} />
        <MoveButton task={task} onMenu={onMenu} className="-my-2.5 -mr-2 h-8 w-8" />
      </div>
      <div className={clsx("text-[13px] leading-snug", task.status === "done" && task.resolution === "wont_fix" ? "text-muted" : "text-fg")}>{task.title}</div>
      {task.attention_reason && task.status === "needs_attention" && (
        <div className="mt-2 rounded-md bg-st-attention/[0.08] px-2 py-1.5 text-[12px] leading-snug text-amber-200/90">
          <div className="line-clamp-3">{task.attention_reason}</div>
        </div>
      )}
      {wait && <WaitReason wait={wait} className="mt-1 line-clamp-2 text-[12px] leading-snug text-muted" />}
      {!!task.todos?.length && <CardTodos todos={task.todos} />}
      {(task.branch || task.pr_url || task.external_links.length > 0 || task.cost_usd > 0 || showsPreview(task)) && (
        <div className="mt-2 flex items-center gap-2 text-[11px] text-faint">
          <TaskArtifacts task={task} />
          {cost(task.cost_usd) && <span className="ml-auto shrink-0">{cost(task.cost_usd)}</span>}
        </div>
      )}
      {!!progress?.total && (
        <div className="absolute inset-x-0 bottom-0 h-[3px] bg-line" title={`${progress.done} of ${progress.total} tasks done`}>
          <div
            className={clsx("h-full", progress.done === progress.total ? "bg-st-done" : "bg-accent")}
            style={{ width: `${(100 * progress.done) / progress.total}%` }}
          />
        </div>
      )}
    </div>
  )
})

export const TaskRow = memo(function TaskRow({
  task,
  project,
  progress,
  onMenu,
}: {
  task: Task
  project?: Project | undefined
  progress?: Progress | undefined
  onMenu?: OnMenu | undefined
}) {
  const open = usePanelOpen(task.id)
  const wait = agentWaiting(task)
  const selectable = useSelectable(task.id)
  return (
    <div
      draggable
      onDragStart={dragTask(task)}
      {...opensTask(task, open)}
      onContextMenu={menuHandler(task, onMenu)}
      {...selectable}
      className={clsx(
        "flex cursor-pointer items-start gap-3 px-4 py-2.5 transition-colors outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent focus-visible:ring-inset narrow:flex-wrap narrow:gap-x-2 narrow:px-3",
        open ? "bg-raised shadow-[inset_2px_0_0_var(--color-accent)]" : unreadInReview(task) ? "bg-st-review/[0.1]" : "bg-panel/60",
      )}
    >
      <span className="relative pt-0.5">
        <StatusIcon status={task.status} />
        <NewInReview task={task} className="absolute -top-0.5 -right-1" />
      </span>
      <span className="w-14 shrink-0 pt-px font-mono text-[11.5px] text-faint narrow:w-auto">
        {keyPrefix(task, project)}-{task.number}
      </span>
      <div className="min-w-0 flex-1 narrow:order-last narrow:basis-full narrow:pl-[22px]">
        <div className="truncate text-[13px] text-fg narrow:line-clamp-2 narrow:whitespace-normal">{task.title}</div>
        {task.attention_reason && task.status === "needs_attention" && (
          <div className="mt-0.5 line-clamp-2 text-[12px] text-amber-200/80">{task.attention_reason}</div>
        )}
        {wait && <WaitReason wait={wait} className="mt-0.5 truncate text-[12px] text-muted" />}
      </div>
      <div className="flex shrink-0 items-center gap-3 pt-px text-[11.5px] text-faint narrow:min-w-0 narrow:flex-1 narrow:gap-2 narrow:overflow-hidden">
        <TaskMarks task={task} />
        <TaskBadges task={task} project={project} progress={progress} />
        {task.running && <RunState task={task} />}
        <ResolutionBadge task={task} />
        <TaskArtifacts task={task} />
        <AgentIcon task={task} />
        {cost(task.cost_usd) && <span>{cost(task.cost_usd)}</span>}
        <span className="w-14 text-right narrow:ml-auto narrow:w-auto narrow:shrink-0">
          <ActivityTime task={task} />
        </span>
      </div>
      <MoveButton task={task} onMenu={onMenu} className="-my-1.5 -mr-1.5 h-8 w-8" />
    </div>
  )
})
