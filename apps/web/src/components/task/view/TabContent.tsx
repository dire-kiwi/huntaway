import {
  isAssistant,
  isPenThread,
  isPensThread,
  isStackThread,
  ownWorkDir,
  type DocumentType,
  type HostProject as Project,
  type HostTask as Task,
} from "@huntaway/client"
import { Suspense, useEffect, type ReactNode } from "react"
import { WithHeldChoice } from "../../board/MergesInto"
import { EmptyBox } from "../../ui"
import { preloadable } from "../../ui/preloadable"
import { ActionLog } from "../ActionLog"
import { DocumentView } from "../Document"
import { ReviewSummary } from "../Review"
import { Thread } from "../Thread"
import { Composer } from "../thread/Composer"
import { isWorkflowTab, WorkflowTabView } from "../Workflows"
import { DetailsTab } from "./details/Details"
import type { Mode, Tab } from "./layout"

const emptyThread = (children: ReactNode) => <EmptyBox className="rounded-xl text-[13px]">{children}</EmptyBox>
const NOT_STARTED = emptyThread(
  <>
    No agent has worked on this yet. Press <span className="text-fg">Start</span> or send instructions below; the task description is included automatically.
  </>,
)
const ASSISTANT_EMPTY = emptyThread(
  "This is your assistant: one conversation that lasts, outside every project. Ask it anything; it hands code work to project tasks.",
)
const PENS_EMPTY = emptyThread(
  "This thread keeps your pens: the tabs over the profile's board. Tell it what you're working on, or what to park, and it puts those tasks in pens, makes, renames and orders them, and hides the ones you're not on.",
)
const PEN_EMPTY = emptyThread(
  "This is the pen's own thread: one conversation that lasts, about the tasks in this pen. Its agent can say how they're going, add tasks to the pen, start or chase them, and keep notes on what the pen is for.",
)
const STACK_EMPTY = emptyThread(
  "This is the stack's own thread: one conversation that lasts, about the stack as a whole. Ask it to restack the levels onto each other, push them or put their pull requests right; the levels' agents hand it that work too.",
)

const ChangesView = preloadable(() => import("../../changes/Changes").then((m) => m.ChangesView))
const CodeView = preloadable(() => import("../../code/Code").then((m) => m.CodeView))
const MemoryView = preloadable(() => import("../Memory").then((m) => m.MemoryView))
const BriefView = preloadable(() => import("../Brief").then((m) => m.BriefView))
const Routines = preloadable(() => import("../Routines").then((m) => m.Routines))

export function preloadTabs() {
  for (const c of [ChangesView, CodeView, MemoryView, BriefView, Routines]) c.preload()
}

export function TabContent({
  task,
  project,
  mode,
  tab,
  shown,
  docShown,
  wide,
  summaries,
  onShowThread,
  onShowCode,
}: {
  task: Task
  project: Project | undefined
  mode: Mode
  wide: boolean
  tab: Tab
  shown: Tab
  docShown: DocumentType | undefined
  summaries: boolean
  onShowThread: () => void
  onShowCode: () => void
}) {
  useEffect(preloadTabs, [])
  const placeholder = isAssistant(task)
    ? "Message your assistant…"
    : isPensThread(task)
      ? "What are you working on? E.g. today it's the pricing page and the footer fix"
      : isPenThread(task)
        ? "Ask about this pen's tasks, or what to do next: e.g. how's it going, or add a task for the footer fix"
        : undefined
  if (shown === "thread")
    return (
      <WithHeldChoice task={task} project={project}>
        <Thread
          key={`${task.host_id}:${task.id}`}
          task={task}
          cwd={task.worktree_path ?? ownWorkDir(task) ?? project?.repo_path}
          empty={
            isAssistant(task)
              ? ASSISTANT_EMPTY
              : isPensThread(task)
                ? PENS_EMPTY
                : isPenThread(task)
                  ? PEN_EMPTY
                  : isStackThread(task)
                    ? STACK_EMPTY
                    : NOT_STARTED
          }
          placeholder={placeholder}
          summaries={summaries}
        />
      </WithHeldChoice>
    )
  if (docShown) return <DocumentView key={`${task.id}:${docShown}`} task={task} label={docShown} onShowThread={onShowThread} />
  const content =
    shown === "memory" ? (
      <Suspense fallback={null}>
        <MemoryView key={`${task.host_id}:${task.id}`} task={task} onShowThread={onShowThread} />
      </Suspense>
    ) : tab === "changes" ? (
      <Suspense fallback={null}>
        <ChangesView task={task} onShowCode={onShowCode} />
      </Suspense>
    ) : tab === "code" ? (
      <Suspense fallback={null}>
        <CodeView task={task} />
      </Suspense>
    ) : shown === "review" ? (
      <div className="h-full overflow-y-auto p-4">
        <ReviewSummary task={task} />
      </div>
    ) : isWorkflowTab(shown) ? (
      <div className="h-full overflow-y-auto">
        <div className="mx-auto max-w-3xl px-5 py-5">
          <WorkflowTabView task={task} label={shown.slice(3)} />
        </div>
      </div>
    ) : shown === "actions" ? (
      <ActionLog task={task} />
    ) : shown === "brief" ? (
      <Suspense fallback={null}>
        <BriefView key={`${task.host_id}:${task.id}`} assistant={task} />
      </Suspense>
    ) : shown === "routines" ? (
      <Suspense fallback={null}>
        <Routines assistant={task} />
      </Suspense>
    ) : shown === "details" ? (
      <DetailsTab key={task.id} task={task} mode={mode} columns={wide} />
    ) : null
  if (!content) return null
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="min-h-0 flex-1">{content}</div>
      <div className="border-t border-line pt-3 narrow:pt-2">
        <Composer key={task.id} task={task} placeholder={placeholder} onSend={onShowThread} />
      </div>
    </div>
  )
}
