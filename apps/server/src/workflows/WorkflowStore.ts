import { Context, Effect, Layer, Schema } from "effect"
import {
  ProjectId,
  TaskId,
  Timestamp,
  WorkflowGraph,
  WorkflowId,
  WorkflowNodeRun,
  WorkflowRunId,
  WorkflowRunSource,
  WorkflowRunState,
} from "@huntaway/contracts"
import type { Workflow } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, JsonColumn, rowsOf, toJson } from "../platform/columns.ts"
import { KEPT_RUNS } from "./graph.ts"
import type { RunState } from "./graph.ts"

const EMPTY_GRAPH: WorkflowGraph = { nodes: [], edges: [] }

export const WorkflowRow = Schema.Struct({
  id: WorkflowId,
  project_id: ProjectId,
  name: Schema.String,
  enabled: Bit,
  graph: JsonColumn(WorkflowGraph, EMPTY_GRAPH),
  created_at: Timestamp,
  updated_at: Timestamp,
})

export const RunRow = Schema.Struct({
  id: WorkflowRunId,
  workflow_id: WorkflowId,
  task_id: TaskId,
  source: WorkflowRunSource,
  state: WorkflowRunState,
  head: Schema.NullOr(Schema.String),
  task_run: Schema.NullOr(Schema.String),
  graph: JsonColumn(WorkflowGraph, EMPTY_GRAPH),
  nodes: JsonColumn(Schema.Record(Schema.String, WorkflowNodeRun), {}),
  rounds: JsonColumn(Schema.Record(Schema.String, Schema.Int), {}),
  detail: Schema.NullOr(Schema.String),
  created_at: Timestamp,
  updated_at: Timestamp,
  finished_at: Schema.NullOr(Timestamp),
})

const workflows = rowsOf(WorkflowRow)
const runs = rowsOf(RunRow)
const ids = rowsOf(Schema.Struct({ task_id: TaskId }))
const sorted = <T>(m: Readonly<Record<string, T>>): Record<string, T> =>
  Object.fromEntries(Object.entries(m).toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
const first = <A>(found: Effect.Effect<ReadonlyArray<A>>) => Effect.map(found, (list) => list[0] ?? null)
const RUN_COLUMNS = "id, workflow_id, task_id, source, state, head, task_run, graph, nodes, rounds, detail, created_at, updated_at, finished_at"

export type WorkflowStoreShape = Context.Service.Shape<typeof WorkflowStore>

export class WorkflowStore extends Context.Service<WorkflowStore>()("huntaway-server/workflows/WorkflowStore", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const cols = sql.literal(RUN_COLUMNS)
    const wfCols = sql.literal("id, project_id, name, enabled, graph, created_at, updated_at")

    return {
      list: (project: ProjectId) => workflows(sql`SELECT ${wfCols} FROM workflows WHERE project_id = ${project} ORDER BY created_at, id`),
      get: (id: string) => first(workflows(sql`SELECT ${wfCols} FROM workflows WHERE id = ${id}`)),
      insert: (w: Workflow) =>
        Effect.gen(function* () {
          yield* sql`INSERT INTO workflows ${sql.insert({ ...w, enabled: w.enabled ? 1 : 0, graph: yield* toJson(w.graph) })}`
        }).pipe(Effect.orDie),
      update: (id: WorkflowId, w: Pick<Workflow, "name" | "graph" | "enabled" | "updated_at">) =>
        Effect.gen(function* () {
          yield* sql`UPDATE workflows SET name = ${w.name}, graph = ${yield* toJson(w.graph)}, enabled = ${w.enabled ? 1 : 0},
            updated_at = ${w.updated_at} WHERE id = ${id}`
        }).pipe(Effect.orDie),
      delete: (id: WorkflowId) => sql`DELETE FROM workflows WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      getRun: (id: string) => first(runs(sql`SELECT ${cols} FROM workflow_runs WHERE id = ${id}`)),
      insertRun: (r: RunState) =>
        Effect.gen(function* () {
          yield* sql`INSERT INTO workflow_runs ${sql.insert({
            ...r,
            graph: yield* toJson(r.graph),
            nodes: yield* toJson(sorted(r.nodes)),
            rounds: yield* toJson(sorted(r.rounds)),
          })}`
          yield* sql`DELETE FROM workflow_runs WHERE workflow_id = ${r.workflow_id} AND task_id = ${r.task_id} AND state != 'running'
            AND seq NOT IN (SELECT seq FROM workflow_runs WHERE workflow_id = ${r.workflow_id} AND task_id = ${r.task_id}
              ORDER BY seq DESC LIMIT ${KEPT_RUNS})`
        }).pipe(Effect.orDie),
      saveRun: (r: RunState) =>
        Effect.gen(function* () {
          yield* sql`UPDATE workflow_runs SET state = ${r.state}, nodes = ${yield* toJson(sorted(r.nodes))}, rounds = ${yield* toJson(sorted(r.rounds))},
            detail = ${r.detail}, updated_at = ${r.updated_at}, finished_at = ${r.finished_at}, source = ${r.source}, task_run = ${r.task_run}
            WHERE id = ${r.id}`
        }).pipe(Effect.orDie),
      latestRun: (workflow: WorkflowId, task: TaskId) =>
        first(runs(sql`SELECT ${cols} FROM workflow_runs WHERE workflow_id = ${workflow} AND task_id = ${task} ORDER BY seq DESC LIMIT 1`)),
      earlierRuns: (workflow: WorkflowId, task: TaskId, except: string, done = false) =>
        runs(sql`SELECT ${cols} FROM workflow_runs WHERE workflow_id = ${workflow} AND task_id = ${task} AND id != ${except}
          ${done ? sql`AND state = 'done'` : sql``} ORDER BY seq DESC LIMIT ${KEPT_RUNS}`),
      running: (task: TaskId | null) =>
        runs(
          task === null
            ? sql`SELECT ${cols} FROM workflow_runs WHERE state = 'running' ORDER BY seq`
            : sql`SELECT ${cols} FROM workflow_runs WHERE state = 'running' AND task_id = ${task} ORDER BY seq`,
        ),
      runsOfTask: (task: TaskId) => runs(sql`SELECT ${cols} FROM workflow_runs WHERE task_id = ${task} ORDER BY seq DESC`),
      tasksOf: (workflow: WorkflowId) =>
        Effect.map(ids(sql`SELECT DISTINCT task_id FROM workflow_runs WHERE workflow_id = ${workflow}`), (rows) => rows.map((r) => r.task_id)),
      setDisabledMcpServers: (thread: TaskId, names: ReadonlyArray<string>) =>
        Effect.gen(function* () {
          const text = yield* toJson(names)
          yield* sql`INSERT INTO thread_tools (task_id, disabled_mcp_servers) VALUES (${thread}, ${text})
            ON CONFLICT(task_id) DO UPDATE SET disabled_mcp_servers = excluded.disabled_mcp_servers`
        }).pipe(Effect.orDie),
    }
  }),
}) {
  static readonly layer = Layer.effect(WorkflowStore, WorkflowStore.make)
}
