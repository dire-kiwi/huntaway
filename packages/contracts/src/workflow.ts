import { Schema } from "effect"
import { ProjectId, TaskId, WorkflowId, WorkflowRunId } from "./ids.ts"
import { NullStr, OptBool, OptKeyBool, OptKeyStr, OptStr, StrArr } from "./schema.ts"
import { Status } from "./task.ts"
import { Timestamp } from "./time.ts"

export const WorkflowJoin = Schema.Literals(["any", "all"])
export type WorkflowJoin = typeof WorkflowJoin.Type

export const WorkflowDoneWhen = Schema.Literals(["run_end", "finish"])
export type WorkflowDoneWhen = typeof WorkflowDoneWhen.Type

export const WorkflowCheck = Schema.Literals(["changed", "has_commits", "has_pr", "task_type", "label"])
export type WorkflowCheck = typeof WorkflowCheck.Type

export const WorkflowOutput = Schema.Literals(["text", "verdict"])
export type WorkflowOutput = typeof WorkflowOutput.Type

const place = { id: Schema.String, x: Schema.Finite, y: Schema.Finite, join: Schema.optionalKey(WorkflowJoin), label: OptKeyStr }

export const ColumnNode = Schema.Struct({
  kind: Schema.Literal("column"),
  status: Status,
  prompt: Schema.String,
  done_when: Schema.optionalKey(WorkflowDoneWhen),
  max_rounds: Schema.optionalKey(Schema.Int),
  ...place,
})

export const AgentNode = Schema.Struct({
  kind: Schema.Literal("agent"),
  name: Schema.String,
  prompt: Schema.String,
  output: WorkflowOutput,
  claude_config_id: OptKeyStr,
  model: OptKeyStr,
  effort: OptKeyStr,
  skills: Schema.optionalKey(StrArr),
  disabled_mcp_servers: Schema.optionalKey(StrArr),
  tab: OptKeyStr,
  input_only: OptKeyBool,
  keep_conversation: OptKeyBool,
  ...place,
})

export const WorkflowNode = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("trigger"), on: Schema.Literal("manual"), ...place }),
  ColumnNode,
  Schema.Struct({ kind: Schema.Literal("condition"), check: WorkflowCheck, value: OptKeyStr, ...place }),
  AgentNode,
  Schema.Struct({ kind: Schema.Literal("split"), weights: Schema.Array(Schema.Finite), each_run: OptKeyBool, ...place }),
  Schema.Struct({ kind: Schema.Literal("send_to_task"), message: Schema.String, max_rounds: Schema.Int, ...place }),
  Schema.Struct({ kind: Schema.Literal("open_pr"), title: Schema.String, body: Schema.String, draft: OptKeyBool, ...place }),
  Schema.Struct({ kind: Schema.Literal("text"), text: Schema.String, ...place }),
  Schema.Struct({ kind: Schema.Literal("task"), ...place }),
  Schema.Struct({ kind: Schema.Literal("project_prompt"), which: Schema.Literals(["start", "review", "merge"]), ...place }),
  Schema.Struct({ kind: Schema.Literal("compose"), template: Schema.String, ...place }),
  Schema.Struct({ kind: Schema.Literal("join"), separator: Schema.String, count: Schema.Int, ...place }),
  Schema.Struct({ kind: Schema.Literal("switch"), check: WorkflowCheck, value: OptKeyStr, ...place }),
])
export type WorkflowNode = typeof WorkflowNode.Type
export type WorkflowNodeKindName = WorkflowNode["kind"]

export const WorkflowEdge = Schema.Struct({ from: Schema.String, port: Schema.String, to: Schema.String, input: OptKeyStr })
export interface WorkflowEdge extends Schema.Schema.Type<typeof WorkflowEdge> {}

export const WorkflowGraph = Schema.Struct({ nodes: Schema.Array(WorkflowNode), edges: Schema.Array(WorkflowEdge) })
export interface WorkflowGraph extends Schema.Schema.Type<typeof WorkflowGraph> {}

export const Workflow = Schema.Struct({
  id: WorkflowId,
  project_id: ProjectId,
  name: Schema.String,
  enabled: Schema.Boolean,
  graph: WorkflowGraph,
  created_at: Timestamp,
  updated_at: Timestamp,
})
export type Workflow = typeof Workflow.Type

export const NewWorkflow = Schema.Struct({ project_id: ProjectId, name: Schema.String, graph: WorkflowGraph, enabled: OptBool })

export const WorkflowPatch = Schema.Struct({ name: OptStr, graph: Schema.optional(WorkflowGraph), enabled: OptBool })
export interface WorkflowPatch extends Schema.Schema.Type<typeof WorkflowPatch> {}

export const WorkflowNodeRun = Schema.Struct({
  state: Schema.Literals(["pending", "running", "done", "skipped", "failed", "stopped"]),
  port: OptKeyStr,
  thread_id: Schema.optionalKey(TaskId),
  label: OptKeyStr,
  text: OptKeyStr,
  verdict: Schema.optionalKey(Schema.Literals(["pass", "issues"])),
  issues: Schema.optionalKey(StrArr),
  after_run: OptKeyStr,
  start: OptKeyBool,
  started_at: Schema.optionalKey(Timestamp),
  finished_at: Schema.optionalKey(Timestamp),
})
export type WorkflowNodeRun = typeof WorkflowNodeRun.Type

export const WorkflowRunSource = Schema.Literals(["status", "finished", "merged", "manual"])
export type WorkflowRunSource = typeof WorkflowRunSource.Type

export const WorkflowRunState = Schema.Literals(["running", "done", "stopped"])
export type WorkflowRunState = typeof WorkflowRunState.Type

export const WorkflowRun = Schema.Struct({
  id: WorkflowRunId,
  workflow_id: WorkflowId,
  workflow_name: NullStr,
  task_id: TaskId,
  source: WorkflowRunSource,
  state: WorkflowRunState,
  head: NullStr,
  graph: WorkflowGraph,
  nodes: Schema.Record(Schema.String, WorkflowNodeRun),
  rounds: Schema.Record(Schema.String, Schema.Int),
  detail: NullStr,
  created_at: Timestamp,
  updated_at: Timestamp,
  finished_at: Schema.NullOr(Timestamp),
})
export interface WorkflowRun extends Schema.Schema.Type<typeof WorkflowRun> {}

export const TaskWorkflowRuns = Schema.Struct({
  runs: Schema.Array(WorkflowRun),
  workflows: Schema.Array(Schema.Struct({ id: WorkflowId, name: Schema.String, enabled: Schema.Boolean })),
})
export interface TaskWorkflowRuns extends Schema.Schema.Type<typeof TaskWorkflowRuns> {}

const WORKFLOW_DATA_KINDS: ReadonlySet<WorkflowNodeKindName> = new Set(["text", "task", "project_prompt", "compose", "join", "switch"])
export const WORKFLOW_PATHS: ReadonlyArray<string> = ["a", "b", "c", "d", "e", "f", "g", "h"]
export const WORKFLOW_MAX_WEIGHT = 1000
export const COLUMN_ROUNDS = 3
export const MAX_JOIN = 8

export const isDataNode = (n: Pick<WorkflowNode, "kind">): boolean => WORKFLOW_DATA_KINDS.has(n.kind)

export const templateInputs = (t: string): ReadonlyArray<string> => {
  const out: Array<string> = []
  for (const m of t.matchAll(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g)) {
    const name = m[1]
    if (name !== undefined && !out.includes(name)) out.push(name)
  }
  return out
}

export const workflowDataInputs = (n: WorkflowNode): ReadonlyArray<string> => {
  switch (n.kind) {
    case "column":
      return n.status === "needs_attention" || n.status === "done" ? [] : ["prompt"]
    case "agent":
      return ["prompt"]
    case "send_to_task":
      return ["message"]
    case "open_pr":
      return ["title", "body"]
    case "compose":
      return templateInputs(n.template)
    case "join":
      return Array.from({ length: Math.min(Math.max(n.count, 1), MAX_JOIN) }, (_, i) => `in${i + 1}`)
    case "switch":
      return ["yes", "no"]
    case "trigger":
    case "condition":
    case "split":
    case "text":
    case "task":
    case "project_prompt":
    default:
      return []
  }
}

const DATA_OUTPUTS: Record<WorkflowNodeKindName, ReadonlyArray<string>> = {
  agent: ["text", "issues", "verdict"],
  open_pr: ["url"],
  split: ["path"],
  column: ["next"],
  task: ["title", "description", "key", "branch", "commit", "pr", "labels"],
  text: ["text"],
  project_prompt: ["text"],
  compose: ["text"],
  join: ["text"],
  switch: ["text"],
  trigger: [],
  condition: [],
  send_to_task: [],
}

export const workflowDataOutputs = (n: WorkflowNode): ReadonlyArray<string> => DATA_OUTPUTS[n.kind]

export const workflowPorts = (n: WorkflowNode): ReadonlyArray<string> => {
  switch (n.kind) {
    case "trigger":
      return ["out"]
    case "column":
      return ["done"]
    case "condition":
      return ["yes", "no"]
    case "agent":
      return n.output === "verdict" ? ["pass", "issues", "failed"] : ["done", "failed"]
    case "send_to_task":
      return ["sent", "exhausted"]
    case "open_pr":
      return ["opened", "exists", "failed"]
    case "split":
      return WORKFLOW_PATHS.slice(0, Math.min(Math.max(n.weights.length, 0), WORKFLOW_PATHS.length))
    case "text":
    case "task":
    case "project_prompt":
    case "compose":
    case "join":
    case "switch":
    default:
      return []
  }
}

export const workflowWire = (g: Pick<WorkflowGraph, "edges">, id: string, input: string): WorkflowEdge | undefined =>
  g.edges.find((e) => e.to === id && e.input === input)

export const workflowWaits = (n: WorkflowNode, g: Pick<WorkflowGraph, "edges">): boolean =>
  n.kind === "column" &&
  (n.status === "in_progress" || n.status === "ready_for_merge" || n.prompt.trim() !== "" || workflowWire(g, n.id, "prompt") !== undefined)

export const workflowWaitingAt = (r: Pick<WorkflowRun, "graph" | "nodes" | "state">): Extract<WorkflowNode, { readonly kind: "column" }> | null => {
  if (r.state !== "running") return null
  for (const n of r.graph.nodes) if (n.kind === "column" && r.nodes[n.id]?.start === true && r.nodes[n.id]?.state === "running") return n
  return null
}
