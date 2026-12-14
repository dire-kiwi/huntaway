import { Effect, FileSystem, Layer, Option, Result, Schema } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProjectId, TaskId, Timestamp, WorkflowId, WorkflowRunId } from "@huntaway/contracts"
import type { Item, Task, Workflow, WorkflowGraph, WorkflowNodeRun } from "@huntaway/contracts"
import { fakeAgent, git, gitRepo, TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { Checkpoints } from "../../git/Checkpoints.ts"
import { Reactor } from "../../lifecycle/Reactor.ts"
import { Actor } from "../../platform/Changes.ts"
import { toJson } from "../../platform/columns.ts"
import type { ServerConfigShape } from "../../platform/ServerConfig.ts"
import { ProjectRepo } from "../../projects/ProjectRepo.ts"
import { ReviewRepo } from "../../review/ReviewRepo.ts"
import { RunEnds } from "../../runs/RunEnds.ts"
import { RunOutput } from "../../runs/RunOutput.ts"
import { Runs } from "../../runs/Runs.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import type { RunState } from "../graph.ts"
import { readGraph } from "../read.ts"
import { WorkflowEngine } from "../WorkflowEngine.ts"
import { Workflows } from "../Workflows.ts"
import { WorkflowStore } from "../WorkflowStore.ts"

export const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
export const PROJECT = ProjectId.make("pr")
export const TASK = TaskId.make("t1")
const Json = Schema.fromJsonString(Schema.Unknown)
export type BoardR = Scope.Scope | Layer.Success<ReturnType<typeof TestBoard>>

export const onBoard = <A, E>(effect: Effect.Effect<A, E, BoardR>, config: Partial<ServerConfigShape> = {}) =>
  Effect.scoped(Effect.flatMap(Layer.build(TestBoard(config)), (services) => Effect.provideContext(Effect.scoped(effect), services)))

export interface Setup {
  readonly status?: Task["status"]
  readonly project?: Readonly<Record<string, unknown>>
  readonly task?: Readonly<Record<string, unknown>>
  readonly elsewhere?: boolean
}

export const workable = (options: Setup = {}) =>
  Effect.gen(function* () {
    const [sql, dir] = [yield* SqlClient.SqlClient, yield* gitRepo]
    yield* git(dir, ["checkout", "-q", "-b", "ia/x-1"])
    if (options.elsewhere !== true) yield* git(dir, ["commit", "-q", "--allow-empty", "-m", "work"])
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    const proj = { id: PROJECT, profile_id: "p", name: "x", key: "X", repo_path: dir, scratch_path: `${dir}/.s`, worktrees_root: `${dir}/.w` }
    yield* sql`INSERT INTO projects ${sql.insert({ ...proj, base_branch: "main", use_workflows: 1, is_git: 1, created_at: AT, ...options.project })}`
    const t1 = { id: TASK, profile_id: "p", project_id: PROJECT, number: 1, title: "Fix the thing", description: "Make it work." }
    const t2 = { status: options.status ?? "in_review", use_worktree: 1, worktree_state: "ready", worktree_path: dir, branch: "ia/x-1" }
    yield* sql`INSERT INTO tasks ${sql.insert({ ...t1, ...t2, last_activity_at: AT, created_at: AT, updated_at: AT, ...options.task })}`
    return dir
  }).pipe(Effect.orDie)

export const col = (id: string, status: string, o?: object) => ({ id, kind: "column", status, ...o })
export const trig = (id: string, on: string, o?: object) => ({ id, kind: "trigger", on, ...o })
export const cond = (id: string, check: string, o?: object) => ({ id, kind: "condition", check, ...o })
export const agt = (id: string, name: string, o?: object) => ({ id, kind: "agent", name, ...o })
export const setSt = (id: string, status: string) => ({ id, kind: "set_status", status })

export const g = (nodes: ReadonlyArray<object>, spec = "") => ({
  nodes,
  edges: spec
    ? spec.split(",").map((s) => {
        const [lhs = "", rhs = ""] = s.trim().split("->")
        const [from = "", port = ""] = lhs.split(":")
        const [to = "", input] = rhs.split(".")
        return input === undefined ? { from, port, to } : { from, port, to, input }
      })
    : [],
})

export const readGraphSync = (raw: unknown): WorkflowGraph => {
  const r = readGraph(raw)
  if (Result.isFailure(r)) throw new Error(r.failure)
  return r.success
}

export const graphOf = (raw: unknown) => {
  const r = readGraph(raw)
  return Result.isFailure(r) ? Effect.die(r.failure) : Effect.succeed(r.success)
}

export const make = (raw: unknown, name = "Review", enabled = true) =>
  Effect.flatMap(graphOf(raw), (parsed) => Effect.flatMap(Workflows, (w) => w.create({ project_id: PROJECT, name, graph: parsed, enabled }))).pipe(Effect.orDie)

export const updateGraph = (id: WorkflowId, raw: unknown) =>
  Effect.flatMap(graphOf(raw), (parsed) => Effect.flatMap(Workflows, (w) => w.update(id, { graph: parsed }))).pipe(Effect.orDie)

export const setTask = (id: TaskId, columns: Readonly<Record<string, unknown>>) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const row: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(columns)) row[k] = v !== null && typeof v === "object" ? yield* toJson(v) : typeof v === "boolean" ? (v ? 1 : 0) : v
    yield* sql`UPDATE tasks SET ${sql.update(row)} WHERE id = ${id}`
  }).pipe(Effect.orDie)

export const setProject = (columns: Readonly<Record<string, unknown>>) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`UPDATE projects SET ${sql.update(columns)} WHERE id = ${PROJECT}`).pipe(Effect.orDie)

export const task = (id: TaskId = TASK) =>
  Effect.flatMap(TaskRepo, (r) =>
    Effect.filterOrElse(
      r.get(id),
      (t): t is Task => t !== null,
      () => Effect.die(`task ${id} is gone`),
    ),
  )

export const settle = Effect.gen(function* () {
  const [sql, runs, reactor, eng, checkpoints] = [yield* SqlClient.SqlClient, yield* Runs, yield* Reactor, yield* WorkflowEngine, yield* Checkpoints]
  for (let i = 0; i < 6; i++) {
    yield* reactor.idle
    yield* eng.idle
    for (const { id } of yield* sql<{ readonly id: TaskId }>`SELECT id FROM tasks`.pipe(Effect.orDie)) {
      yield* runs.launched(id)
      yield* checkpoints.settled(id)
    }
    yield* reactor.idle
    yield* eng.idle
  }
})

export const runsOf = (w: Pick<Workflow, "id">, t: TaskId = TASK) =>
  Effect.flatMap(WorkflowStore, (s) => Effect.map(s.runsOfTask(t), (rs) => rs.filter((r) => r.workflow_id === w.id)))

export const latest = (w: Pick<Workflow, "id">, t: TaskId = TASK) =>
  Effect.flatMap(runsOf(w, t), (all) => (all[0] === undefined ? Effect.die("no run") : Effect.succeed(all[0])))

export const states = (run: RunState) =>
  Object.fromEntries(Object.entries(run.nodes).map(([id, r]) => [id, r.port !== undefined ? `${r.state}:${r.port}` : r.state]))

const threadItems = (id: TaskId, type: "notice" | "user_message") =>
  Effect.map(Effect.flatMap(Threads, (t) => t.stored(id)).pipe(Effect.orDie), (s) =>
    s.entries.map((e): Item => e.item).flatMap((i) => (i.type === type ? [i.text] : [])),
  )

export const notices = (id: TaskId = TASK) => threadItems(id, "notice")
export const sent = (id: TaskId = TASK) => threadItems(id, "user_message")
export const lastSent = (id: TaskId = TASK) => Effect.map(sent(id), (all) => all.at(-1) ?? "")

const DATA_KINDS = new Set(["text", "task", "project_prompt", "compose", "join", "switch"])

export const runByHand = (w: Workflow, nodes: Readonly<Record<string, WorkflowNodeRun>>, over: Partial<RunState> = {}) =>
  Effect.gen(function* () {
    const store = yield* WorkflowStore
    const all: Record<string, WorkflowNodeRun> = {}
    for (const n of w.graph.nodes) if (!DATA_KINDS.has(n.kind)) all[n.id] = nodes[n.id] ?? { state: "pending" }
    const base = { workflow_id: WorkflowId.make(w.id), task_id: TASK, source: "manual" as const, state: "running" as const, head: null, task_run: null }
    const rest = { graph: w.graph, nodes: all, rounds: {}, detail: null, created_at: AT, updated_at: AT, finished_at: null }
    const run: RunState = { id: WorkflowRunId.make(`r${(yield* store.runsOfTask(TASK)).length + 1}`), ...base, ...rest, ...over }
    yield* store.insertRun(run)
    return run
  })

export const stepThread = (id: string, title = "Reviewer (Review) of X-1") =>
  Effect.gen(function* () {
    const thread = TaskId.make(id)
    const row = { profile_id: (yield* task()).profile_id, project_id: PROJECT, parent_id: TASK, task_type: "workflow" as const, title, description: "" }
    yield* (yield* ReviewRepo).insertThread(thread, { ...row, model: null, effort: null, claude_config_id: null }, AT)
    return thread
  })

export const stepAgent = (thread: TaskId) => fakeAgent({ task: thread, kind: "review" })

export const output = (agent: FakeAgent, lines: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const [handler, fs] = [yield* RunOutput, yield* FileSystem.FileSystem]
    for (const line of lines) {
      yield* agent.write([line])
      const end = Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size)
      yield* handler.handle(yield* agent.row, yield* Schema.encodeEffect(Json)(line).pipe(Effect.orDie), end)
    }
  })

export const RESULT = { type: "result", subtype: "success", is_error: false, total_cost_usd: 0, num_turns: 1, session_id: "s1" }
export const said = (text: string) => ({ type: "assistant", message: { id: "m1", role: "assistant", content: [{ type: "text", text }] }, session_id: "s1" })

export const ends = (agent: FakeAgent, text: string | null = null, ok = true) =>
  Effect.gen(function* () {
    if (text !== null) yield* output(agent, [said(text)])
    if (ok) yield* output(agent, [RESULT])
    yield* (yield* RunEnds).ended({ _tag: "RunExited", run: agent.run.id, task: agent.run.task_id, exit: { code: ok ? 0 : 1, signal: null }, errorTail: "" })
    yield* settle
  })

export const engine = WorkflowEngine

export const agentFinishes = (options: { readonly finished?: boolean; readonly todos?: ReadonlyArray<unknown> } = {}) =>
  Effect.gen(function* () {
    yield* setTask(TASK, { status: "in_progress", running: true, ...(options.todos !== undefined ? { todos: options.todos } : {}) })
    const agent = yield* fakeAgent({ task: TASK, kind: "prompt" })
    if (options.finished === true) yield* (yield* SqlClient.SqlClient)`UPDATE runs SET finished = 1 WHERE id = ${agent.run.id}`.pipe(Effect.orDie)
    yield* ends(agent)
    return agent
  })

export const moveTo = (status: Task["status"]) =>
  Effect.andThen(
    Effect.flatMap(Tasks, (t) => t.update(TASK, { status }, Actor.user)),
    settle,
  )

export const project = Effect.flatMap(ProjectRepo, (r) =>
  Effect.flatMap(r.get(PROJECT), (p) => (Option.isSome(p) ? Effect.succeed(p.value) : Effect.die("the project is gone"))),
)

export const REVIEW = g(
  [
    trig("start", "status", { status: "in_review" }),
    cond("changed", "changed"),
    agt("review", "Reviewer", { output: "verdict", tab: "Review" }),
    { id: "fix", kind: "send_to_task", max_rounds: 1 },
    agt("summary", "Summary", { output: "text", tab: "Summary", prompt: "Summarise {{task.key}}." }),
  ],
  "start:out->changed, changed:yes->review, review:issues->fix, review:pass->summary",
)

export const lifecycle = (o: { readonly work?: object; readonly review?: object; readonly merge?: object } = {}) =>
  g(
    [
      col("work", "in_progress", { prompt: "Build {{task.title}}.", ...o.work }),
      { id: "pr", kind: "open_pr" },
      col("review", "in_review", o.review),
      agt("reviewer", "Reviewer", { output: "verdict" }),
      col("merge", "ready_for_merge", { prompt: "Squash it into {{task.key}}.", ...o.merge }),
    ],
    "work:done->pr, pr:opened->review, pr:exists->review, review:done->reviewer, reviewer:issues->work, reviewer:pass->merge",
  )
