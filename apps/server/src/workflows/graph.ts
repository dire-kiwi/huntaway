import { isDataNode, threadKindOf, workflowPorts, workflowWaits, workflowWire } from "@huntaway/contracts"
import type {
  Status,
  Task,
  TaskId,
  ThreadKindFields,
  Timestamp,
  WorkflowEdge,
  WorkflowGraph,
  WorkflowId,
  WorkflowNode,
  WorkflowNodeRun,
  WorkflowRunId,
  WorkflowRunSource,
  WorkflowRunState,
} from "@huntaway/contracts"
import { workflowDone } from "../prompts/workflowDone.ts"
import { numbered } from "../prompts/workflowFixes.ts"

export type ColumnNode = Extract<WorkflowNode, { readonly kind: "column" }>
export type AgentNode = Extract<WorkflowNode, { readonly kind: "agent" }>

export const MAX_NODES = 80
export const MAX_AGENTS = 8
export const MAX_ROUNDS = 20
export const MAX_TEXT = 20_000
export const KEPT_RUNS = 20
export const WORKFLOW = "workflow"

export interface RunState {
  readonly id: WorkflowRunId
  readonly workflow_id: WorkflowId
  readonly task_id: TaskId
  readonly source: WorkflowRunSource
  readonly state: WorkflowRunState
  readonly head: string | null
  readonly task_run: string | null
  readonly graph: WorkflowGraph
  readonly nodes: Readonly<Record<string, WorkflowNodeRun>>
  readonly rounds: Readonly<Record<string, number>>
  readonly detail: string | null
  readonly created_at: Timestamp
  readonly updated_at: Timestamp
  readonly finished_at: Timestamp | null
}

export const isData = isDataNode
export const ports = workflowPorts
export const wire = workflowWire
export const agentWorks = (n: WorkflowNode, g: WorkflowGraph): boolean => workflowWaits(n, g)
export const flowEdges = (g: WorkflowGraph): ReadonlyArray<WorkflowEdge> => g.edges.filter((e) => e.input === undefined)
export const graphNode = (g: WorkflowGraph, id: string): WorkflowNode | undefined => g.nodes.find((n) => n.id === id)
export const triggerNode = (g: WorkflowGraph): WorkflowNode | undefined => g.nodes.find((n) => n.kind === "trigger")
export const columnNode = (g: WorkflowGraph, status: Status): ColumnNode | undefined =>
  g.nodes.find((n): n is ColumnNode => n.kind === "column" && n.status === status)
export const pathName = (port: string): string => port.toUpperCase()

const STATUS_LABELS: Readonly<Record<Status, string>> = {
  backlog: "Backlog",
  todo: "To do",
  in_progress: "In progress",
  needs_attention: "Needs attention",
  in_review: "In review",
  ready_for_merge: "Ready for merge",
  done: "Done",
}
export const statusLabel = (status: Status): string => STATUS_LABELS[status]

const NODE_NAMES: Readonly<Record<string, string>> = {
  trigger: "Trigger",
  condition: "Condition",
  send_to_task: "Send to the task's agent",
  open_pr: "Open a pull request",
  split: "A/B test",
}
export const nodeName = (n: WorkflowNode): string =>
  n.kind === "agent" ? n.name : n.kind === "column" ? statusLabel(n.status) : (NODE_NAMES[n.kind] ?? n.kind)

export const afterDone = (g: WorkflowGraph, id: string): ReadonlyArray<string> => {
  const out: Array<string> = []
  const seen = new Set<string>([id])
  const edges = flowEdges(g)
  let next = edges.filter((e) => e.from === id && e.port === "done").map((e) => e.to)
  while (next.length > 0) {
    const later: Array<string> = []
    for (const to of next) {
      if (seen.has(to)) continue
      seen.add(to)
      const n = graphNode(g, to)
      if (n === undefined) continue
      if (n.kind === "column") {
        out.push(`moves the task to ${statusLabel(n.status)}`)
        continue
      }
      if (n.kind === "open_pr") out.push("pushes your branch and opens its pull request (so don't open one yourself)")
      else if (n.kind === "agent") out.push(n.output === "verdict" ? `has "${n.name}" review your work` : `has "${n.name}" read your work`)
      else if (n.kind === "send_to_task") out.push("sends you what it found to fix")
      later.push(...edges.filter((e) => e.from === to && e.port !== "failed" && e.port !== "exhausted").map((e) => e.to))
    }
    next = later
  }
  return out.filter((x, i) => out.indexOf(x) === i)
}

export const afterMerge = (g: WorkflowGraph): ReadonlySet<string> => {
  const merge = columnNode(g, "ready_for_merge")
  if (merge === undefined) return new Set()
  const edges = flowEdges(g)
  const reach = (from: string, first: (e: WorkflowEdge) => boolean): Set<string> => {
    const out = new Set<string>()
    for (const stack = [from]; stack.length > 0;) {
      const id = stack.pop()
      if (id === undefined || out.has(id)) continue
      out.add(id)
      for (const e of edges) if (e.from === id && (id !== from || first(e)) && graphNode(g, e.to)?.kind !== "column") stack.push(e.to)
    }
    return out
  }
  const merged = reach(merge.id, (e) => e.port === "done")
  for (const n of g.nodes) {
    if (n.id === merge.id || (n.kind !== "column" && n.kind !== "trigger")) continue
    for (const id of reach(n.id, () => true)) if (id !== merge.id) merged.delete(id)
  }
  return merged
}

export const opensPr = (g: WorkflowGraph, id: string): boolean => {
  const seen = new Set<string>([id])
  const edges = flowEdges(g)
  const stack = edges.filter((e) => e.from === id && e.port === "done").map((e) => e.to)
  for (let to = stack.pop(); to !== undefined; to = stack.pop()) {
    if (seen.has(to)) continue
    seen.add(to)
    const n = graphNode(g, to)
    if (n === undefined || n.kind === "column") continue
    if (n.kind === "open_pr") return true
    stack.push(...edges.filter((e) => e.from === to).map((e) => e.to))
  }
  return false
}

export const upstream = (g: WorkflowGraph, id: string): ReadonlyArray<AgentNode> => {
  const seen = new Set<string>()
  const edges = flowEdges(g)
  for (const stack = [id]; stack.length > 0;) {
    const to = stack.pop()
    for (const e of edges) {
      if (e.to !== to || seen.has(e.from)) continue
      seen.add(e.from)
      stack.push(e.from)
    }
  }
  return g.nodes.filter((n): n is AgentNode => n.kind === "agent" && n.id !== id && seen.has(n.id))
}

export const doneNote = (g: WorkflowGraph, n: ColumnNode): string => workflowDone(afterDone(g, n.id), n.done_when === "finish")
export const mergeFinishThen = (g: WorkflowGraph, n: ColumnNode): ReadonlyArray<string> | null => {
  const then = afterDone(g, n.id)
  return then.includes(`moves the task to ${statusLabel("done")}`) ? then : null
}
export const takesStartPrompt = (task: ThreadKindFields): boolean => threadKindOf(task)._tag === "Code"
export const asksFinish = (node: ColumnNode, takesStart: boolean): boolean => node.done_when === "finish" && (node.status !== "in_progress" || takesStart)
export const unfinishedReason = (status: Status): string =>
  `The agent ended its turn without saying its work in ${statusLabel(status)} is done (with finish_work)`

const PENDING: WorkflowNodeRun = { state: "pending" }
export const runNode = (run: Pick<RunState, "nodes">, id: string): WorkflowNodeRun => run.nodes[id] ?? PENDING
export const settled = (r: WorkflowNodeRun): boolean => r.state !== "pending" && r.state !== "running"
export const withNode = <R extends Pick<RunState, "nodes">>(run: R, id: string, f: (r: WorkflowNodeRun) => WorkflowNodeRun): R => ({
  ...run,
  nodes: { ...run.nodes, [id]: f(runNode(run, id)) },
})
export const dropPort = ({ port: _port, ...rest }: WorkflowNodeRun): WorkflowNodeRun => rest
export const dropText = ({ text: _text, ...rest }: WorkflowNodeRun): WorkflowNodeRun => rest

export const startNode = (run: Pick<RunState, "nodes" | "graph">): WorkflowNode | undefined => {
  const id = Object.keys(run.nodes).find((k) => run.nodes[k]?.start === true)
  return id === undefined ? undefined : graphNode(run.graph, id)
}

export const waitingColumn = (run: Pick<RunState, "nodes" | "graph">): ColumnNode | null =>
  run.graph.nodes.find((n): n is ColumnNode => n.kind === "column" && run.nodes[n.id]?.start === true && run.nodes[n.id]?.state === "running") ?? null

export const plan = <R extends Pick<RunState, "nodes" | "graph">>(start: R, at: Timestamp): { readonly run: R; readonly ready: ReadonlyArray<string> } => {
  let run = start
  const edges = flowEdges(run.graph)
  for (;;) {
    const ready: Array<string> = []
    let changed = false
    for (const n of run.graph.nodes) {
      if (isData(n) || runNode(run, n.id).state !== "pending") continue
      const incoming = edges.filter((e) => e.to === n.id)
      const current = run
      if (
        !incoming.every((e) =>
          graphNode(current.graph, e.from)?.kind === "column" ? runNode(current, e.from).state !== "running" : settled(runNode(current, e.from)),
        )
      ) {
        continue
      }
      const taken = incoming.filter((e) => {
        const from = runNode(current, e.from)
        return from.state !== "skipped" && from.port === e.port
      }).length
      const go = taken > 0 && ((n.join ?? "any") === "any" || taken === incoming.length)
      run = withNode(run, n.id, (r) => (go ? { ...r, state: "running", started_at: at } : { ...r, state: "skipped" }))
      if (go) ready.push(n.id)
      changed = true
    }
    if (ready.length > 0 || !changed) return { run, ready }
  }
}

export const reachable = (run: Pick<RunState, "nodes" | "graph">): ReadonlySet<string> => {
  const from = startNode(run)
  const seen = new Set<string>()
  if (from === undefined) return seen
  const edges = flowEdges(run.graph)
  for (const stack = [from.id]; stack.length > 0;) {
    const id = stack.pop()
    if (id === undefined || seen.has(id)) continue
    seen.add(id)
    if (id !== from.id && graphNode(run.graph, id)?.kind === "column") continue
    for (const e of edges) if (e.from === id) stack.push(e.to)
  }
  return seen
}

export const settle = <R extends RunState>(run: R, at: Timestamp): R | null => {
  if (run.state !== "running" || run.graph.nodes.some((n) => !isData(n) && !settled(runNode(run, n.id)))) return null
  const reach = reachable(run)
  const rounds = { ...run.rounds }
  for (const n of run.graph.nodes) {
    if ((n.kind === "send_to_task" || (n.kind === "column" && n.status === "in_progress")) && runNode(run, n.id).state === "skipped" && reach.has(n.id)) {
      delete rounds[n.id]
    }
  }
  return { ...run, rounds, state: "done", finished_at: at, updated_at: at }
}

export const endNodes = <R extends Pick<RunState, "nodes" | "graph">>(
  start: R,
  why: string,
  at: Timestamp,
): { readonly run: R; readonly threads: ReadonlyArray<TaskId> } => {
  let run = start
  const threads: Array<TaskId> = []
  for (const n of start.graph.nodes) {
    if (isData(n)) continue
    const r = runNode(run, n.id)
    if (r.state === "pending") run = withNode(run, n.id, (x) => ({ ...x, state: "skipped" }))
    else if (r.state === "running") {
      run = withNode(run, n.id, (x) => ({ ...dropPort(x), state: "stopped", text: why, finished_at: at }))
      if (r.thread_id !== undefined) threads.push(r.thread_id)
    }
  }
  return { run, threads }
}

export const failedSteps = (run: Pick<RunState, "nodes" | "graph">): ReadonlyArray<string> =>
  run.graph.nodes.filter((n) => runNode(run, n.id).state === "failed").map((n) => `${nodeName(n)}: ${runNode(run, n.id).text ?? ""}`)

const firstLine = (s: string) => s.split("\n")[0] ?? ""

export const releaseReason = (run: Pick<RunState, "nodes" | "graph" | "state" | "detail">, name: string, why: string | null): string | null => {
  if (why !== null) return `The workflow "${name}" ${why}`
  if (run.state === "stopped") return `The workflow "${name}" was stopped before it moved the task${run.detail !== null ? `: ${run.detail}` : ""}`
  const failed = run.graph.nodes.find((n) => runNode(run, n.id).state === "failed")
  return failed === undefined ? null : `The workflow "${name}" failed at ${nodeName(failed)}: ${firstLine(runNode(run, failed.id).text ?? "")}`
}

export const mergeLeftReason = (run: Pick<RunState, "nodes" | "graph" | "state">, name: string, why: string | null): string => {
  if (why !== null) return `The workflow "${name}" ${why}`
  if (run.state === "stopped") return `The workflow "${name}" was stopped before it moved the merged task to Done`
  const failed = run.graph.nodes.find((n) => runNode(run, n.id).state === "failed")
  return failed !== undefined
    ? `The workflow "${name}" failed at ${nodeName(failed)} after the merge: ${firstLine(runNode(run, failed.id).text ?? "")}`
    : `The workflow "${name}" ended without moving the merged task to Done`
}

export const movedReason = (run: Pick<RunState, "nodes" | "graph">, name: string): string => {
  const failed = failedSteps(run)
  return failed.length > 0 ? `The workflow "${name}" failed at ${firstLine(failed[0] ?? "")}` : `The workflow "${name}" moved it here`
}

export const runIssues = (run: Pick<RunState, "nodes" | "graph">): ReadonlyArray<string> => {
  const steps = run.graph.nodes.flatMap((n) => {
    if (n.kind !== "agent" || n.output !== "verdict") return []
    const r = run.nodes[n.id]
    return r?.port === "issues" ? ([[n.name, r]] as const) : []
  })
  return steps.flatMap(([name, r]) => (r.issues ?? []).map((i) => (steps.length > 1 ? `(${name}) ${i}` : i)))
}

export const exhaustedReason = (workflow: string, issues: number, used: number): string => {
  if (issues === 0) return `The workflow "${workflow}" is out of rounds`
  const base = `The workflow "${workflow}" found ${issues} serious issue${issues === 1 ? "" : "s"}`
  return used === 0 ? base : `${base} after ${used === 1 ? "a round" : `${used} rounds`} of fixes`
}

export const outOfRoundsReason = (workflow: string, issues: number, used: number): string =>
  issues === 0
    ? `The workflow "${workflow}" gave the agent its work ${used === 1 ? "once" : `${used} times`} in a row, as many as it can`
    : `The workflow "${workflow}" found ${issues} serious issue${issues === 1 ? "" : "s"} after ${used === 1 ? "a round" : `${used} rounds`} of fixes`

export const pickPath = (
  node: Extract<WorkflowNode, { readonly kind: "split" }>,
  kept: string | null,
  x: number,
): { readonly port: string; readonly share: number; readonly kept: boolean } | null => {
  const paths = ports(node)
  const weight = (p: string) => node.weights[paths.indexOf(p)] ?? 0
  if (node.each_run !== true && kept !== null && weight(kept) > 0) return { port: kept, share: 0, kept: true }
  const total = paths.reduce((sum, p) => sum + weight(p), 0)
  if (!(total > 0)) return null
  let left = x * total
  let port = paths.findLast((p) => weight(p) > 0) ?? "a"
  for (const p of paths) {
    if (weight(p) <= 0) continue
    if (left < weight(p)) {
      port = p
      break
    }
    left -= weight(p)
  }
  return { port, share: Math.round((weight(port) / total) * 100), kept: false }
}

export const plainCheck = (task: Pick<Task, "pr_url" | "task_type" | "labels">, check: string, value: string | null): boolean =>
  check === "has_pr"
    ? (task.pr_url?.trim() ?? "") !== ""
    : check === "task_type"
      ? (task.task_type ?? "code") === (value ?? "code")
      : check === "label" && value !== null && task.labels.some((l) => l === value)

export interface ValueSource {
  readonly graph: WorkflowGraph
  readonly workflow: string
  readonly task: Pick<Task, "title" | "description" | "branch" | "pr_url" | "labels" | "task_type">
  readonly key: string
  readonly run: Pick<RunState, "id" | "nodes" | "graph" | "head"> | null
  readonly earlier: ReadonlyArray<Pick<RunState, "nodes">>
  readonly projectPrompts: { readonly start: string; readonly review: string; readonly merge: string }
}

export const render = (text: string, src: Pick<ValueSource, "task" | "key" | "workflow" | "run">, vars: Readonly<Record<string, string>> = {}): string => {
  const { task, run } = src
  const builtins: Readonly<Record<string, string>> = {
    "task.key": src.key,
    "task.title": task.title,
    "task.description": task.description,
    branch: task.branch ?? "",
    commit: run?.head ?? "",
    workflow: src.workflow,
    issues: run !== null ? numbered(runIssues(run)) : "",
  }
  return text.replace(/\{\{([^}]*)\}\}/g, (whole, raw: string) => {
    const name = raw.trim()
    if (Object.hasOwn(vars, name)) return vars[name] ?? whole
    if (Object.hasOwn(builtins, name)) return builtins[name] ?? whole
    const dot = name.indexOf(".")
    const id = dot >= 0 ? name.slice(0, dot) : ""
    const r = dot >= 0 ? run?.nodes[id] : undefined
    if (r === undefined) return whole
    const field = name.slice(dot + 1)
    if (field === "text") return r.text ?? ""
    if (field === "issues") return numbered(r.issues ?? [])
    if (field === "verdict") return r.verdict ?? ""
    if (field === "path" && run !== null && graphNode(run.graph, id)?.kind === "split") return r.port !== undefined ? r.port.toUpperCase() : ""
    return whole
  })
}

export const stepOutput = (src: Pick<ValueSource, "run" | "earlier">, id: string): WorkflowNodeRun | null => {
  const now = src.run?.nodes[id]
  if (now?.state === "done") return now
  for (const r of src.earlier) if (r.nodes[id]?.state === "done") return r.nodes[id] ?? null
  return null
}

export const inputValue = (src: ValueSource, node: Pick<WorkflowNode, "id">, input: string, own: string): string => {
  const e = wire(src.graph, node.id, input)
  return e === undefined ? render(own, src) : outputValue(src, e.from, e.port, 0)
}

export const outputValue = (src: ValueSource, id: string, port: string, depth: number): string => {
  const n = graphNode(src.graph, id)
  if (n === undefined || depth > 40) return ""
  const input = (name: string): string => {
    const e = wire(src.graph, id, name)
    return e !== undefined ? outputValue(src, e.from, e.port, depth + 1) : ""
  }
  const { task } = src
  switch (n.kind) {
    case "agent": {
      const r = stepOutput(src, id)
      return r === null ? "" : port === "issues" ? numbered(r.issues ?? []) : port === "verdict" ? (r.verdict ?? "") : (r.text ?? "")
    }
    case "open_pr":
      return stepOutput(src, id)?.text ?? task.pr_url ?? ""
    case "split":
      return stepOutput(src, id)?.text ?? ""
    case "column":
      return doneNote(src.graph, n)
    case "text":
      return render(n.text, src)
    case "task": {
      const map: Readonly<Record<string, string>> = {
        title: task.title,
        description: task.description,
        key: src.key,
        branch: task.branch ?? "",
        commit: src.run?.head ?? "",
        pr: task.pr_url ?? "",
        labels: task.labels.join(", "),
      }
      return map[port] ?? ""
    }
    case "project_prompt":
      return src.projectPrompts[n.which]
    case "compose": {
      const vars: Record<string, string> = {}
      for (const m of n.template.matchAll(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g)) {
        const name = m[1]
        if (name !== undefined && !Object.hasOwn(vars, name) && wire(src.graph, id, name) !== undefined) vars[name] = input(name)
      }
      return render(n.template, src, vars)
    }
    case "join":
      return Array.from({ length: Math.min(Math.max(n.count, 1), 8) }, (_, i) => input(`in${i + 1}`).trim())
        .filter((t) => t !== "")
        .join(n.separator.replaceAll("\\n", "\n"))
    case "switch":
      return input(plainCheck(task, n.check, n.value ?? null) ? "yes" : "no")
    case "trigger":
    case "condition":
    case "send_to_task":
    default:
      return ""
  }
}

export const columnText = (src: ValueSource, n: ColumnNode, fallback: string): string => {
  const own = inputValue(src, n, "prompt", n.prompt).trim() || fallback
  const note = src.graph.edges.some((e) => e.input !== undefined && e.from === n.id && e.port === "next") ? "" : doneNote(src.graph, n)
  return note !== "" && own !== "" ? `${own}\n\n${note}` : note || own
}

export const withNote = (text: string, note: string): string => (note !== "" && !text.includes(note) ? `${text}\n\n${note}` : text)

export const lastRan = <R extends Pick<RunState, "nodes">>(runs: ReadonlyArray<R>, id: string): R | null =>
  runs.find((r) => r.nodes[id]?.state !== undefined && r.nodes[id]?.state !== "pending" && r.nodes[id]?.state !== "skipped") ?? null

export const keptPath = (runs: ReadonlyArray<Pick<RunState, "nodes" | "graph">>, id: string): string | null => {
  for (const r of runs) {
    const n = r.nodes[id]
    if (n?.state === "done" && n.port !== undefined) return graphNode(r.graph, id)?.kind === "split" ? n.port : null
  }
  return null
}

export const changedSince = (run: Pick<RunState, "source" | "head" | "task_run">, last: Pick<RunState, "head" | "task_run"> | null): boolean =>
  run.source === "manual" || last === null || last.head !== run.head || last.task_run !== run.task_run
