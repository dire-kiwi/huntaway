import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { AsyncResult, Atom } from "effect/reactivity"
import { Check, FilePen, FolderX, GitMerge, Unlink } from "lucide-react"
import { query, type HostTask as Task } from "@huntaway/client"
import type { MergeWork } from "@huntaway/contracts"
import { useVisible } from "../../state/visibility"

const notRead: Atom.Atom<AsyncResult.AsyncResult<MergeWork>> = Atom.make(AsyncResult.initial())
export const marksMergeWork = (task: Task) => task.status === "in_review" && task.kind === "task" && !!task.project_id && !!task.branch

export function useMergeWork(task: Task): MergeWork | null {
  const visible = useVisible()
  const read = useAtomValue<AsyncResult.AsyncResult<MergeWork, unknown>>(
    marksMergeWork(task) ? query("git.mergeWork", task.host_id, { id: task.id }, { refresh: visible ? "60 seconds" : undefined, focus: true }) : notRead,
  )
  return marksMergeWork(task) ? AsyncResult.getOrElse(read, () => null) : null
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

export interface MergeWorkFacts {
  readonly tone: "changes" | "nothing" | "gone" | "unknown"
  readonly short: string
  readonly long: string
}

export function mergeWorkFacts(w: MergeWork): MergeWorkFacts {
  const base = w.base ?? "its base branch"
  const commits = w.commits ?? 0
  const uncommitted = w.uncommitted ?? 0
  const lost = w.worktree === "gone" ? "; its worktree's folder is gone" : ""
  if (w.branch === "gone")
    return {
      tone: "gone",
      short: "branch gone",
      long: `Its branch is gone${w.worktree === "gone" ? ", and so is its worktree" : ""}${uncommitted > 0 ? `; its worktree has ${plural(uncommitted, "file")} with uncommitted changes` : ""}`,
    }
  if (commits > 0 || uncommitted > 0) {
    const parts = [
      ...(commits > 0 ? [`${plural(commits, "commit")} not on ${base}`] : []),
      ...(uncommitted > 0 ? [`${plural(uncommitted, "file")} with uncommitted changes`] : []),
    ]
    return { tone: "changes", short: "", long: `To merge: ${parts.join(", ")}${lost}` }
  }
  if (w.commits === null) return { tone: "unknown", short: "", long: `Couldn't count its commits against ${base}${lost}` }
  if (w.worktree === "gone") return { tone: "gone", short: "worktree gone", long: `Nothing to merge into ${base}, but its worktree's folder is gone` }
  return { tone: "nothing", short: "nothing to merge", long: `Nothing to merge: ${base} has all of its commits, and nothing is uncommitted` }
}

const toneClass = (tone: MergeWorkFacts["tone"], fallback: string) => (tone === "changes" ? "text-st-merge" : tone === "gone" ? "text-amber-300/80" : fallback)

export function MergeWorkMark({ task, className }: { task: Task; className?: string | undefined }) {
  const w = useMergeWork(task)
  if (!w) return null
  const facts = mergeWorkFacts(w)
  if (facts.tone === "unknown") return null
  return (
    <span
      title={facts.long}
      aria-label={facts.long}
      data-merge-work={facts.tone}
      className={clsx("inline-flex shrink-0 items-center gap-1 whitespace-nowrap", toneClass(facts.tone, "text-faint"), className)}
    >
      {facts.tone === "changes" ? (
        <>
          {!!w.commits && (
            <span className="inline-flex items-center gap-0.5">
              <GitMerge size={11} />
              {w.commits}
            </span>
          )}
          {!!w.uncommitted && (
            <span className="inline-flex items-center gap-0.5">
              <FilePen size={11} />
              {w.uncommitted}
            </span>
          )}
          {w.worktree === "gone" && <FolderX size={11} className="text-amber-300/80" />}
        </>
      ) : (
        <>
          {facts.tone === "nothing" ? <Check size={11} /> : w.branch === "gone" ? <Unlink size={11} /> : <FolderX size={11} />}
          {facts.short}
        </>
      )}
    </span>
  )
}

export function MergeWorkLine({ task, className }: { task: Task; className?: string | undefined }) {
  const w = useMergeWork(task)
  if (!w) return null
  const facts = mergeWorkFacts(w)
  const Icon = facts.tone === "nothing" ? Check : facts.tone === "gone" ? FolderX : GitMerge
  return (
    <span data-merge-work={facts.tone} className={clsx("flex items-start gap-1.5 text-[12px]", toneClass(facts.tone, "text-muted"), className)}>
      <Icon size={12} className="mt-0.5 shrink-0" />
      <span className="min-w-0">{facts.long}</span>
    </span>
  )
}
