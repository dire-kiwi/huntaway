import { assert } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { CallId, TaskId } from "@huntaway/contracts"
import type { Profile, Project, Task } from "@huntaway/contracts"
import { fakeAgent, tempDir } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { Actor } from "../../../platform/Changes.ts"
import { Profiles } from "../../../profiles/Profiles.ts"
import { Projects } from "../../../projects/Projects.ts"
import { Tasks } from "../../../tasks/Tasks.ts"
import type { ToolResult } from "../../tool.ts"
import { ToolCalls } from "../../ToolCalls.ts"

const AT = "2026-11-12T00:00:00.000Z"

export const profile = (name: string, agentAccess: ReadonlyArray<string> = []) =>
  Effect.flatMap(Profiles, (profiles) => profiles.create({ name, agent_access: agentAccess })).pipe(Effect.orDie)
export const grant = (p: Profile, names: ReadonlyArray<string>) =>
  Effect.flatMap(Profiles, (profiles) => profiles.update(p.id, { agent_access: names })).pipe(Effect.orDie)
export const project = (p: Profile, name: string, key: string) =>
  Effect.gen(function* () {
    return yield* (yield* Projects).create({ profile_id: p.id, name, key, repo_path: `${yield* tempDir}/${name}` })
  }).pipe(Effect.orDie)
export const task = (p: Project, title: string, fields: { readonly use_worktree?: boolean } = {}) =>
  Effect.flatMap(Tasks, (tasks) => tasks.create({ project_id: p.id, title, use_worktree: fields.use_worktree ?? false }, Actor.user)).pipe(Effect.orDie)
export const setTask = (id: string, columns: Readonly<Record<string, string | number | null>>) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`UPDATE tasks SET ${sql.update(columns)} WHERE id = ${id}`).pipe(Effect.asVoid, Effect.orDie)

export const assistant = (p: Profile) =>
  Effect.gen(function* () {
    const id = TaskId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    yield* (yield* SqlClient.SqlClient)`INSERT INTO tasks (id, profile_id, title, status, task_type, number, last_activity_at, created_at, updated_at)
      VALUES (${id}, ${p.id}, 'Assistant', 'todo', 'assistant', 1, ${AT}, ${AT}, ${AT})`
    return id
  }).pipe(Effect.orDie)

export const agentOf = (p: Profile) =>
  Effect.gen(function* () {
    const found = yield* (yield* SqlClient.SqlClient)<{
      readonly id: TaskId
    }>`SELECT id FROM tasks WHERE profile_id = ${p.id} AND task_type = 'assistant'`.pipe(Effect.orDie)
    return yield* fakeAgent({ task: found[0]?.id ?? (yield* assistant(p)) })
  })
export const agentOn = (t: Task) => fakeAgent({ task: t.id })

export const callServer = (agent: FakeAgent, server: "huntaway" | "settings", tool: string, args: unknown, id?: string) =>
  Effect.gen(function* () {
    const call_id = CallId.make(id ?? (yield* (yield* SecureRandom.SecureRandom).uuidV4()))
    return yield* (yield* ToolCalls).call({ call_id, run: agent.run.id, server, tool, args })
  })
export const call = (agent: FakeAgent, tool: string, args: unknown, id?: string) => callServer(agent, "huntaway", tool, args, id)
export const settingsCall = (agent: FakeAgent, tool: string, args: unknown, id?: string) => callServer(agent, "settings", tool, args, id)

export const bound = (agent: FakeAgent, server: "huntaway" | "settings" = "huntaway") => ({
  call: (tool: string, args: unknown, id?: string) => callServer(agent, server, tool, args, id),
  ok: (tool: string, args: unknown, id?: string) => Effect.map(callServer(agent, server, tool, args, id), ok),
  err: (tool: string, args: unknown, id?: string) => Effect.map(callServer(agent, server, tool, args, id), err),
  list: (tool: string, args: unknown, id?: string) => Effect.map(callServer(agent, server, tool, args, id), list),
})

export const boardSetup = (key = "KIW", name = "kiwicd") =>
  Effect.gen(function* () {
    const p = yield* profile("personal")
    const proj = yield* project(p, name, key)
    const me = yield* agentOf(p)
    return { p, proj, me, m: bound(me), s: bound(me, "settings") }
  })

const AnObject = Schema.Record(Schema.String, Schema.Unknown)
const Objects = Schema.Array(AnObject)

export const ok = (result: ToolResult): Readonly<Record<string, unknown>> =>
  result._tag === "Err" ? assert.fail(`it failed: ${result.message}`) : Schema.is(AnObject)(result.value) ? result.value : assert.fail("not an object")
export const list = (result: ToolResult): ReadonlyArray<Readonly<Record<string, unknown>>> =>
  result._tag === "Err" ? assert.fail(`it failed: ${result.message}`) : Schema.is(Objects)(result.value) ? result.value : assert.fail("not a list")
export const err = (result: ToolResult): string => (result._tag === "Err" ? result.message : assert.fail(`it didn't fail: ${String(result.value)}`))
export const keys = (rows: ReadonlyArray<Readonly<Record<string, unknown>>>, field: string) => rows.map((r) => `${String(r["profile"])}:${String(r[field])}`)
export const at = (v: unknown, ...path: ReadonlyArray<string>): unknown =>
  path.reduce<unknown>((x, k) => (typeof x === "object" && x !== null && !Array.isArray(x) ? Object.entries(x).find(([n]) => n === k)?.[1] : undefined), v)
export const nth = (v: unknown, i = 0): unknown => (Array.isArray(v) ? v[i] : undefined)
export const pick = (v: unknown, ...fields: ReadonlyArray<string>) => fields.map((f) => at(v, ...f.split(".")))
export const byText = (a: unknown, b: unknown) => String(a).localeCompare(String(b))
export const str = (v: Readonly<Record<string, unknown>>, field: string): string =>
  typeof v[field] === "string" ? v[field] : assert.fail(`${field} is not a string: ${String(v[field])}`)
export const idOf = (v: Readonly<Record<string, unknown>>) => TaskId.make(str(v, "id"))
export const eq = <T>(a: T, b: T, msg?: string) => assert.strictEqual(a, b, msg)
export const deep = <T>(a: T, b: T, msg?: string) => assert.deepStrictEqual(a, b, msg)
export const inc = (a: string, b: string, msg?: string) => assert.include(a, b, msg)
