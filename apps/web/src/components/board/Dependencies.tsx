import { clsx } from "clsx"
import { Clock, Link2, X } from "lucide-react"
import { useShallow } from "../boardHelpers"
import { dependencyQueued, isLearningThread, isMerged, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import { openTask } from "../../state/route"

import { CARD_BADGE, Select, StatusIcon, Wide } from "../ui"
import { useMutation } from "../../state/mutation"
import { TaskId } from "@huntaway/contracts"
import { useBoard } from "../../state/board"

/** The tasks a task depends on that are still on the board, in its order. */
function useDependencies(task: Task): Task[] {
  return useBoard(useShallow((s) => (task.depends_on ?? []).map((id) => s.tasks[id]).filter((t): t is Task => !!t)))
}

const keyOf = (t: Task, project?: Project | null) => `${project?.key ?? "T"}-${t.number}`

/** On a card: queued for its dependencies, or which ones it's still waiting on. `compact`: icons and numbers, and the words once the card has room. */
export function DependencyBadge({ task, project, compact }: { task: Task; project?: Project | undefined; compact?: boolean | undefined }) {
  const unmet = useDependencies(task).filter((t) => !isMerged(t))
  if (dependencyQueued(task)) {
    const keys = unmet.map((t) => keyOf(t, project)).join(", ")
    return (
      <span
        className={clsx(CARD_BADGE, "text-muted")}
        title={`Queued: its agent starts once ${keys || "the tasks it depends on"} ${unmet.length === 1 ? "is" : "are"} merged`}
      >
        <Clock size={11} /> {compact ? <Wide>queued</Wide> : "queued"}
      </span>
    )
  }
  if (!unmet.length || task.status === "done") return null
  // "138", or "IA-138" with room; "2", or "2 deps".
  const [only] = unmet
  const label = !compact ? (
    only && unmet.length === 1 ? (
      keyOf(only, project)
    ) : (
      `${unmet.length} deps`
    )
  ) : only && unmet.length === 1 ? (
    <span>
      <Wide>{project?.key ?? "T"}-</Wide>
      {only.number}
    </span>
  ) : (
    <span>
      {unmet.length}
      <Wide> deps</Wide>
    </span>
  )
  return (
    <span className={CARD_BADGE} title={`Depends on ${unmet.map((t) => `${keyOf(t, project)} (${t.title})`).join(", ")} being merged`}>
      <Link2 size={11} /> {label}
    </span>
  )
}

/** The task view's list of dependencies, with adding and removing; `listOnly` leaves out adding one (the sidebar's, which shows it only when there are some). */
export function Dependencies({ task, project, listOnly }: { task: Task; project?: Project | null | undefined; listOnly?: boolean | undefined }) {
  const deps = useDependencies(task)
  // Tasks in the same project it could depend on: not itself, not already listed, not merged.
  const candidates = useBoard(
    useShallow((s) =>
      Object.values(s.tasks)
        // Not a thread under a task (a stack's own, HE-105), nor a learning subject's (HE-127), which are never done.
        .filter(
          (t) =>
            t.kind === "task" &&
            !t.parent_id &&
            !isLearningThread(t) &&
            t.project_id === task.project_id &&
            t.id !== task.id &&
            !isMerged(t) &&
            !(task.depends_on ?? []).includes(t.id),
        )
        .toSorted((a, b) => b.number - a.number),
    ),
  )
  const [{ error: err }, update] = useMutation("tasks.update")
  const save = (ids: string[]) => void update(task.host_id, { id: task.id, patch: { depends_on: ids.map((i) => TaskId.make(i)) } })
  const unmet = deps.filter((t) => !isMerged(t))

  return (
    <div className="space-y-2">
      {deps.length > 0 ? (
        <ul className="space-y-0.5">
          {deps.map((d) => (
            <li key={d.id} className="group flex items-center gap-2 rounded-md px-1 py-1 text-[12.5px] hover:bg-white/[0.03]">
              <StatusIcon status={d.status} size={13} />
              <button className="flex min-w-0 flex-1 items-center gap-1.5 text-left" onClick={() => openTask(d.id)}>
                <span className="shrink-0 font-mono text-[11.5px] text-faint">{keyOf(d, project)}</span>
                <span className="truncate text-muted group-hover:text-fg">{d.title}</span>
              </button>
              {isMerged(d) && <span className="shrink-0 text-[11px] text-st-done">merged</span>}
              <button
                className="shrink-0 text-faint opacity-0 group-hover:opacity-100 hover:text-fg"
                title="Remove this dependency"
                onClick={() => save((task.depends_on ?? []).filter((id) => id !== d.id))}
              >
                <X size={12} />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <div className="text-[12.5px] text-faint">Starts whenever it's moved to In progress.</div>
      )}
      {unmet.length > 0 && !dependencyQueued(task) && !task.running && !["done", "ready_for_merge"].includes(task.status) && (
        <div className="text-[12px] text-faint">Moved to In progress, it waits for these to be merged before its agent starts.</div>
      )}
      {!listOnly && candidates.length > 0 && (
        <Select
          value=""
          onChange={(v) => v && save([...(task.depends_on ?? []), v])}
          className="h-7 w-full rounded-md border border-line bg-panel px-2 text-[12px] text-muted outline-none"
        >
          <option value="">Add a task it depends on…</option>
          {candidates.map((t) => (
            <option key={t.id} value={t.id}>
              {keyOf(t, project)} {t.title}
            </option>
          ))}
        </Select>
      )}
      {err && <div className="rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300">{err}</div>}
    </div>
  )
}
