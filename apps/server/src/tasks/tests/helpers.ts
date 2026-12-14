import { assert } from "@effect/vitest"
import { Effect } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Status } from "@huntaway/contracts"

export const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
export const eq = (a: unknown, b: unknown, msg?: string) => assert.strictEqual(a, b, msg)
export const deq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
export const isTrue = (v: boolean, msg?: string) => assert.isTrue(v, msg)
export const isFalse = (v: boolean, msg?: string) => assert.isFalse(v, msg)
export const isNull = (v: unknown, msg?: string) => assert.isNull(v, msg)
export const tag = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(effect), (e) => e._tag)
export const uuid = Effect.flatMap(SecureRandom.SecureRandom, (r) => r.uuidV4())

export interface TaskStub {
  readonly id: TaskId
  readonly kind: "task" | "review"
  readonly parent_id: TaskId | null
  readonly status: Status
}

export const newTask = (id?: string) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const task = TaskId.make(id ?? (yield* uuid))
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    yield* sql`INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at) VALUES (${task}, 'p', 'A task', 'in_progress', ${AT}, ${AT}, ${AT})`
    const t: TaskStub = { id: task, kind: "task", parent_id: null, status: "in_progress" }
    return t
  }).pipe(Effect.orDie)

export const setTask = (id: TaskId, fields: { readonly status?: Status; readonly running?: boolean }) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    if (fields.status !== undefined) yield* sql`UPDATE tasks SET status = ${fields.status} WHERE id = ${id}`
    if (fields.running !== undefined) yield* sql`UPDATE tasks SET running = ${fields.running ? 1 : 0} WHERE id = ${id}`
  }).pipe(Effect.orDie)
