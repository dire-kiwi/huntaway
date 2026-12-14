import { type DocumentType } from "@huntaway/client"
import { clsx } from "clsx"
import { ClipboardList, NotebookPen, Sparkles, Workflow } from "lucide-react"
import type { ReactNode } from "react"
import type { Progress } from "../board/TaskCard"
import { CARD_BADGE, ProgressCount, Wide } from "../ui"

type TaskType = "scratch"
type LabelInfo = { id: DocumentType; label: string; icon: ReactNode; file: string; hint: string }

const PLAN: LabelInfo = {
  id: "plan",
  label: "Plan",
  icon: <ClipboardList size={12} />,
  file: "plan.html",
  hint: "A plan its agent publishes with docs, and you iterate on together",
}

export const LABEL_INFO: LabelInfo[] = [
  PLAN,
  {
    id: "artifact",
    label: "Artifact",
    icon: <Sparkles size={12} />,
    file: "artifact.html",
    hint: "A designed page published with docs: a document, explainer, dashboard or prototype",
  },
  { id: "diagram", label: "Diagram", icon: <Workflow size={12} />, file: "diagram.mmd", hint: "A diagram published with docs" },
]

export const SCRATCH_TYPE = {
  id: "scratch" as const,
  label: "Scratch",
  icon: <NotebookPen size={12} />,
  hint: "Its agent works in its own folder, with no worktree, on whatever you ask: in a project it reads the repository, in no project it has none",
}

export const documentInfo = (t: DocumentType): LabelInfo => LABEL_INFO.find((x) => x.id === t) ?? PLAN
export const taskTypeInfo = (t: TaskType | DocumentType): { label: string; icon: ReactNode; hint: string; file?: string | undefined } =>
  t === "scratch" ? SCRATCH_TYPE : documentInfo(t)

export function TaskTypeBadge({ type, progress, compact }: { type: TaskType | DocumentType; progress?: Progress | undefined; compact?: boolean | undefined }) {
  const info = taskTypeInfo(type)
  const title = progress?.total
    ? `${info.label}: ${progress.done} of the ${progress.total} tasks it created are done`
    : compact
      ? `${info.label}: ${info.hint}`
      : info.hint
  return (
    <span className={compact ? clsx(CARD_BADGE, "text-accent") : "flex items-center gap-1 text-accent"} title={title}>
      {info.icon}{" "}
      {progress?.total ? (
        compact ? (
          <ProgressCount progress={progress} />
        ) : (
          `${progress.done}/${progress.total} done`
        )
      ) : compact ? (
        <Wide>{info.label.toLowerCase()}</Wide>
      ) : (
        info.label.toLowerCase()
      )}
    </span>
  )
}
