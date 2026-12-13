import { useAtomValue } from "@effect/atom-react"
import { mutate, workflowRunsAtom, type HostTask as Task, type ListView } from "@huntaway/client"
import { TaskId, workflowWaitingAt, type TaskWorkflowRuns, type WorkflowId, type WorkflowNodeRun, type WorkflowRun } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Atom } from "effect/reactivity"
import { AlertTriangle, CheckCircle2, CircleSlash, Loader2, MessageSquareText, Play, Square, Workflow as WorkflowIcon } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useAction, useMutation } from "../../state/mutation"
import { openTask } from "../../state/route"
import { Button, ErrorBox, timeAgo } from "../ui"
import { Markdown } from "./thread/Markdown"

export const workflowTab = (label: string): string => `wf:${label}`
export const isWorkflowTab = (t: string): boolean => t.startsWith("wf:")
const noRuns: Atom.Atom<ListView<TaskWorkflowRuns>> = Atom.make<ListView<TaskWorkflowRuns>>({ data: null, failed: null })

export function useWorkflowRuns(task: Task | undefined): TaskWorkflowRuns | undefined {
  const on = !!task && task.kind === "task" && !!task.project_id
  return useAtomValue(on ? workflowRunsAtom({ host_id: task.host_id, task_id: task.id }) : noRuns).data ?? undefined
}

export function workflowTabs(data: TaskWorkflowRuns | undefined): string[] {
  const out: string[] = []
  for (const r of (data?.runs ?? []).toReversed())
    for (const n of r.graph.nodes) {
      const state = r.nodes[n.id]?.state
      if (n.kind === "agent" && n.tab && state && state !== "skipped" && !out.includes(n.tab)) out.push(n.tab)
    }
  return out
}

export const workflowRunning = (data: TaskWorkflowRuns | undefined): boolean => !!data?.runs.some((r) => r.state === "running")

function stepState(r: WorkflowNodeRun): { text: string; icon: ReactNode; tone: string } {
  if (r.state === "running")
    return { text: r.verdict ? "Finishing…" : "Running…", icon: <Loader2 size={12} className="animate-spin" />, tone: "text-st-review" }
  if (r.state === "done")
    return r.port === "issues"
      ? { text: "Found issues", icon: <AlertTriangle size={12} />, tone: "text-st-attention" }
      : { text: r.port === "pass" ? "Passed" : "Done", icon: <CheckCircle2 size={12} />, tone: "text-emerald-400" }
  if (r.state === "failed") return { text: "Failed", icon: <AlertTriangle size={12} />, tone: "text-red-400" }
  const text = r.state === "stopped" ? "Stopped" : r.state === "skipped" ? "Skipped" : "Waiting"
  return { text, icon: <CircleSlash size={12} />, tone: "text-faint" }
}

const runLine = (r: WorkflowRun) =>
  `${r.state === "running" ? "Running" : r.state === "stopped" ? "Stopped" : "Finished"} · ${r.source === "manual" ? "run by hand" : "started"} ${timeAgo(r.created_at)}${r.head ? ` on ${r.head.slice(0, 7)}` : ""}`

const ran = (r: WorkflowRun, id: string) => {
  const state = r.nodes[id]?.state
  return state !== undefined && state !== "pending" && state !== "skipped"
}

export function WorkflowTabView({ task, label }: { task: Task; label: string }) {
  const data = useWorkflowRuns(task)
  if (!data) return <div className="text-[12.5px] text-muted">Loading…</div>
  const shown = new Map<string, string[]>()
  const placed = new Set<string>()
  for (const r of data.runs) {
    for (const n of r.graph.nodes) {
      const key = `${r.workflow_id}|${n.id}`
      if (n.kind !== "agent" || n.tab !== label || !r.nodes[n.id] || placed.has(key)) continue
      const pick = data.runs.find((x) => x.workflow_id === r.workflow_id && ran(x, n.id)) ?? r
      placed.add(key)
      shown.set(pick.id, [...(shown.get(pick.id) ?? []), n.id])
    }
  }
  const runs = data.runs.filter((r) => shown.has(r.id))
  if (!runs.length) return <div className="text-[12.5px] text-muted">Nothing here yet: a workflow's steps show their output here once they run.</div>
  return (
    <div className="space-y-5 text-[12.5px]">
      {runs.map((r) => (
        <RunBlock key={r.id} task={task} run={r} label={label} only={shown.get(r.id) ?? []} />
      ))}
    </div>
  )
}

function RunBlock({ task, run, label, only }: { task: Task; run: WorkflowRun; label: string; only: ReadonlyArray<string> }) {
  const steps = run.graph.nodes.flatMap((n) => (n.kind === "agent" && n.tab === label && only.includes(n.id) ? [n] : []))
  const [{ busy, error: err }, act] = useAction()
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-faint">
        <WorkflowIcon size={12} />
        <span className="font-medium text-muted">{run.workflow_name ?? "A deleted workflow"}</span>
        <span>· {runLine(run)}</span>
        {run.detail && run.state === "stopped" && <span>· {run.detail}</span>}
        <span className="ml-auto flex gap-1.5">
          {run.state === "running" ? (
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void act(mutate("workflows.stopRun", task.host_id, { id: run.id }))}>
              <Square size={10} fill="currentColor" /> Stop
            </Button>
          ) : (
            run.workflow_name && (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy || task.running}
                title={task.running ? "Wait for the agent to finish" : "Run the workflow on this task again"}
                onClick={() => void act(mutate("workflows.run", task.host_id, { id: run.workflow_id, task_id: TaskId.make(task.id) }))}
              >
                {busy ? <Loader2 size={11} className="animate-spin" /> : <Play size={11} />} Run again
              </Button>
            )
          )}
        </span>
      </div>
      {steps.map((n) => {
        const r = run.nodes[n.id]
        if (!r) return null
        const st = stepState(r)
        const thread = r.thread_id
        return (
          <div key={n.id} className={clsx("space-y-2", steps.length > 1 && "rounded-md border border-line p-2.5")}>
            <div className={clsx("flex items-center gap-1.5", st.tone)}>
              {st.icon}
              <span>{st.text}</span>
              <span className="font-medium text-fg">· {n.name}</span>
              {r.label && <span className="text-faint">· {r.label}</span>}
            </div>
            {!!r.issues?.length && r.port !== "pass" && (
              <ol className="list-decimal space-y-1.5 pl-5">
                {r.issues.map((issue) => (
                  <li key={issue}>
                    <Markdown text={issue} />
                  </li>
                ))}
              </ol>
            )}
            {r.text && r.state !== "running" && r.state !== "skipped" && (
              <div className={r.state === "done" ? "text-fg" : "text-muted"}>
                <Markdown text={r.text} />
              </div>
            )}
            {thread && (
              <Button size="sm" variant="ghost" onClick={() => openTask(thread)}>
                <MessageSquareText size={12} /> Thread
              </Button>
            )}
          </div>
        )
      })}
      {err && <ErrorBox>{err}</ErrorBox>}
    </div>
  )
}

export function WorkflowsList({ task }: { task: Task }) {
  const data = useWorkflowRuns(task)
  const [busy, setBusy] = useState<string | null>(null)
  const [{ error: err }, runCall] = useMutation("workflows.run")
  if (!data?.workflows.length) return null
  const run = (id: WorkflowId) => {
    setBusy(id)
    void runCall(task.host_id, { id, task_id: TaskId.make(task.id) }).then(() => setBusy(null))
  }
  return (
    <div className="space-y-1.5 text-[12.5px]">
      {data.workflows.map((w) => {
        const last = data.runs.find((r) => r.workflow_id === w.id)
        return (
          <div key={w.id} className="flex items-center gap-2">
            <span
              className={clsx("min-w-0 flex-1 truncate", w.enabled ? "text-muted" : "text-faint")}
              title={w.enabled ? undefined : "Off: it runs only by hand"}
            >
              {w.name}
            </span>
            {last && (
              <span className="shrink-0 text-[11.5px] text-faint">
                {last.state !== "running" ? timeAgo(last.created_at) : workflowWaitingAt(last) ? "waiting for the agent" : "running"}
              </span>
            )}
            {last?.state === "running" ? (
              <Loader2 size={12} className="animate-spin text-st-review" />
            ) : (
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Run ${w.name}`}
                disabled={busy === w.id || task.running}
                title={task.running ? "Wait for the agent to finish" : "Run it on this task now"}
                onClick={() => run(w.id)}
              >
                {busy === w.id ? <Loader2 size={11} className="animate-spin" /> : <Play size={11} />} Run
              </Button>
            )}
          </div>
        )
      })}
      {err && <ErrorBox>{err}</ErrorBox>}
    </div>
  )
}
