import { assert, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Option, Queue, Schema } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Item } from "@huntaway/contracts"
import { fakeAgent, TestBoard, TestRuns } from "@huntaway/testing"
import type { FakeAgent, FakeAgentOptions } from "@huntaway/testing"
import type { Change, RunExitStatus } from "../../platform/Changes.ts"
import type { ServerConfigShape } from "../../platform/ServerConfig.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Threads } from "../../threads/Threads.ts"
import { RunEnds } from "../RunEnds.ts"
import { RunOutput } from "../RunOutput.ts"
import { Runs } from "../Runs.ts"
import type { Outgoing } from "../queue.ts"

export const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
export const OK: RunExitStatus = { code: 0, signal: null }
export const Json = Schema.fromJsonString(Schema.Unknown)

export type BoardEnv = Scope.Scope | Layer.Success<ReturnType<typeof TestBoard>>
export type RunsEnv = Scope.Scope | Layer.Success<ReturnType<typeof TestRuns>>
export type Gen<R, A = void> = Generator<Effect.Effect<unknown, object | string | undefined, R>, A, never>

export const encodeJson = (value: unknown) => (typeof value === "string" ? Effect.succeed(value) : Schema.encodeEffect(Json)(value).pipe(Effect.orDie))

const provideLayer = <A, E, R, LE>(effect: Effect.Effect<A, E, R | Scope.Scope>, layer: Layer.Layer<R, LE>) =>
  Effect.scoped(Effect.flatMap(Layer.build(layer), (services) => Effect.provideContext(Effect.scoped(effect), services)))

export const runBoard = <A, E>(effect: Effect.Effect<A, E, BoardEnv>, config: Partial<ServerConfigShape> = {}) => provideLayer(effect, TestBoard(config))
export const runRuns = <A, E>(effect: Effect.Effect<A, E, RunsEnv>, config: Partial<ServerConfigShape> = {}) =>
  provideLayer(effect, TestRuns(undefined, config))
export const withOutputLines = <A, E>(body: (lines: Queue.Queue<string>) => Effect.Effect<A, E, RunsEnv>, config: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>()
    const out = Layer.succeed(RunOutput, RunOutput.of({ handle: (_, line) => Queue.offer(lines, line).pipe(Effect.asVoid) }))
    return yield* provideLayer(body(lines), TestRuns(out, config))
  })

export const boardTest = <A>(name: string, body: () => Gen<BoardEnv, A>, config?: Partial<ServerConfigShape>) =>
  it.effect(name, () => runBoard(Effect.gen(body), config))
export const boardLive = <A>(name: string, body: () => Gen<BoardEnv, A>, config?: Partial<ServerConfigShape>) =>
  it.live(name, () => runBoard(Effect.gen(body), config))
export const runsTest = <A>(name: string, body: () => Gen<RunsEnv, A>, config?: Partial<ServerConfigShape>) =>
  it.effect(name, () => runRuns(Effect.gen(body), config))
export const linesTest = <A>(name: string, body: (lines: Queue.Queue<string>) => Gen<RunsEnv, A>, config?: Partial<ServerConfigShape>) =>
  it.effect(name, () => withOutputLines((lines) => Effect.gen(() => body(lines)), config))
export const linesLive = <A>(name: string, body: (lines: Queue.Queue<string>) => Gen<RunsEnv, A>, config?: Partial<ServerConfigShape>) =>
  it.live(name, () => withOutputLines((lines) => Effect.gen(() => body(lines)), config))

export const insertProject = (options: { readonly archived?: boolean; readonly name?: string; readonly key?: string } = {}) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, archived_at)
      VALUES ('pr', 'p', ${options.name ?? "Old"}, ${options.key ?? "OLD"}, '/tmp/x', '/tmp/x/s', '/tmp/x/w', ${AT}, ${options.archived === true ? AT : null})`
    return ProjectId.make("pr")
  }).pipe(Effect.orDie)

export const newTask = (
  c: { readonly project?: ProjectId; readonly status?: string; readonly running?: boolean; readonly session?: string | null; readonly type?: string } = {},
) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    const n = yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks`.pipe(Effect.map((rows) => rows[0]?.n ?? 0))
    const [id, live] = [TaskId.make(`t-${n}`), c.running === true ? 1 : 0]
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, number, title, status, running, steerable, session_id, task_type, last_activity_at, created_at, updated_at)
      VALUES (${id}, ${ProfileId.make("p")}, ${c.project ?? null}, ${n + 1}, 'A task', ${c.status ?? "in_progress"}, ${live}, ${live}, ${c.session ?? null}, ${c.type ?? null}, ${AT}, ${AT}, ${AT})`
    return id
  }).pipe(Effect.orDie)

export const runningAgent = (options: FakeAgentOptions = {}) =>
  Effect.gen(function* () {
    const task = options.task ?? (yield* newTask({ running: true, session: "s1" }))
    return { task, agent: yield* fakeAgent({ ...options, task }) }
  })

export const output = (agent: FakeAgent, lines: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const [handler, fs] = [yield* RunOutput, yield* FileSystem.FileSystem]
    for (const line of lines) {
      yield* agent.write([line])
      const end = Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size)
      yield* handler.handle(yield* agent.row, yield* encodeJson(line), end)
    }
  })

export const ended = (agent: FakeAgent, exit: RunExitStatus = OK) =>
  Effect.flatMap(RunEnds, (ends) => ends.ended({ _tag: "RunExited", run: agent.run.id, task: agent.run.task_id, exit, errorTail: "" }))
export const send = (task: TaskId, text: string, more: Partial<Outgoing> = {}) =>
  Effect.flatMap(Runs, (runs) => runs.send(task, { text, source: "user", ...more }))
export const getTask = (id: TaskId) =>
  Effect.gen(function* () {
    const t = yield* (yield* TaskRepo).get(id)
    return t === null ? yield* Effect.die(`task ${id} is gone`) : t
  })
export const items = (id: TaskId) =>
  Effect.flatMap(Threads, (threads) => threads.stored(id).pipe(Effect.orDie)).pipe(Effect.map((s) => s.entries.map((e): Item => e.item)))
export const notices = (id: TaskId, withDetail = false) =>
  Effect.map(items(id), (all) =>
    all.flatMap((i) => (i.type === "notice" ? [withDetail && i.detail !== undefined && i.detail !== null ? `${i.text}: ${i.detail}` : i.text] : [])),
  )
export const userMessages = (id: TaskId) =>
  Effect.map(items(id), (all) => all.flatMap((i) => (i.type === "user_message" ? [{ text: i.text, steered: i.steered === true }] : [])))
export const results = (id: TaskId) => Effect.map(items(id), (all) => all.filter((i) => i.type === "turn_result"))
export const only = <A>(list: ReadonlyArray<A>): A => {
  const [a] = list
  if (a === undefined || list.length !== 1) throw new Error(`expected one, got ${list.length}`)
  return a
}
export const some = <A>(o: Option.Option<A>): A => Option.getOrThrowWith(o, () => new Error("expected some"))
export const runExited = (change: Change) => (change._tag === "RunExited" ? change : assert.fail(`expected RunExited, got ${change._tag}`))
export const claudeReplay = (uuid: string, text: string) => ({ type: "user", isReplay: true, uuid, message: { role: "user", content: text } })
export const claudeResult = (subtype = "success", cost = 0, more: Record<string, unknown> = {}) => ({
  type: "result",
  subtype,
  is_error: subtype !== "success",
  total_cost_usd: cost,
  num_turns: 1,
  session_id: "s1",
  ...more,
})
export const claudeSaid = (text: string) => ({ type: "assistant", parent_tool_use_id: null, message: { content: [{ type: "text", text }] } })
