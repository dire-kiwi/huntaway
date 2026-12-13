import { Context, Effect, Layer, Redacted, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { ProfileId, RunId, TaskId } from "@huntaway/contracts"
import { countOf, exec, firstField, firstOrNull, NullableText, rowsOf } from "./columns.ts"

export const KEYS = {
  url: "telemetry_url",
  database: "telemetry_database",
  user: "telemetry_user",
  password: "telemetry_password",
  logs: "telemetry_logs",
  agents: "telemetry_agents",
  inflight: "telemetry_inflight",
  dropped: "telemetry_dropped",
  since: "telemetry_since",
} as const

export interface TaskContext {
  readonly profile: string
  readonly project_id: string
  readonly project_key: string
  readonly task_id: string
  readonly task_key: string
  readonly task_title: string
}

const ContextRow = Schema.Struct({
  id: Schema.String,
  project_id: NullableText,
  number: Schema.Int,
  title: Schema.String,
  key: NullableText,
  name: Schema.String,
  telemetry: Schema.Int,
  telemetry_titles: Schema.Int,
})
const ProfileRow = Schema.Struct({ name: Schema.String, telemetry: Schema.Int, telemetry_titles: Schema.Int, claude_config_ids: Schema.String })
export const OutboxRow = Schema.Struct({ id: Schema.Int, row: Schema.String, at: Schema.String })
export type OutboxRow = typeof OutboxRow.Type

const readOutbox = rowsOf(OutboxRow)
const readContext = firstOrNull(ContextRow)
const readProfile = firstOrNull(ProfileRow)

export class TelemetryRepo extends Context.Service<TelemetryRepo>()("huntaway-server/platform/TelemetryRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const setting = (key: string) => firstField("value")(sql<{ readonly value: string }>`SELECT value FROM settings WHERE key = ${key}`)
    const setSetting = (key: string, value: string | null) =>
      exec(
        value === null || value === ""
          ? sql`DELETE FROM settings WHERE key = ${key}`
          : sql`INSERT INTO settings (key, value) VALUES (${key}, ${value}) ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
      )
    return {
      setting,
      setSetting,
      password: Effect.map(setting(KEYS.password), (v) => (v === null ? null : Redacted.make(v, { label: "telemetry password" }))),
      add: (target: string, row: string, at: string) => exec(sql`INSERT INTO telemetry_outbox (target, row, at) VALUES (${target}, ${row}, ${at})`),
      size: sql<{ readonly n: number; readonly bytes: number }>`SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(row)), 0) AS bytes FROM telemetry_outbox`.pipe(
        Effect.map((rows) => ({ n: rows[0]?.n ?? 0, bytes: rows[0]?.bytes ?? 0 })),
        Effect.orDie,
      ),
      queued: sql<{ readonly target: string; readonly n: number }>`SELECT target, COUNT(*) AS n FROM telemetry_outbox GROUP BY target`.pipe(Effect.orDie),
      oldestTarget: firstField("target")(sql<{ readonly target: string }>`SELECT target FROM telemetry_outbox ORDER BY id LIMIT 1`),
      rowsOf: (target: string, limit: number) => readOutbox(sql`SELECT id, row, at FROM telemetry_outbox WHERE target = ${target} ORDER BY id LIMIT ${limit}`),
      rowsBetween: (target: string, first: number, last: number) =>
        readOutbox(sql`SELECT id, row, at FROM telemetry_outbox WHERE target = ${target} AND id BETWEEN ${first} AND ${last} ORDER BY id`),
      deleteBetween: (target: string, first: number, last: number) =>
        exec(sql`DELETE FROM telemetry_outbox WHERE target = ${target} AND id BETWEEN ${first} AND ${last}`),
      deleteTarget: (target: string) => exec(sql`DELETE FROM telemetry_outbox WHERE target = ${target}`),
      deleteAll: exec(sql`DELETE FROM telemetry_outbox`),
      nthId: (k: number) => firstField("id")(sql<{ readonly id: number }>`SELECT id FROM telemetry_outbox ORDER BY id LIMIT 1 OFFSET ${k - 1}`),
      deleteUpTo: (id: number) =>
        Effect.gen(function* () {
          const before = yield* countOf(sql`SELECT COUNT(*) AS n FROM telemetry_outbox WHERE id <= ${id}`)
          yield* exec(sql`DELETE FROM telemetry_outbox WHERE id <= ${id}`)
          return before
        }),
      taskContext: (task: TaskId): Effect.Effect<TaskContext | null> =>
        Effect.map(
          readContext(sql`SELECT t.id, t.project_id, t.number, t.title, p.key, f.name, f.telemetry, f.telemetry_titles
              FROM tasks t JOIN profiles f ON f.id = t.profile_id LEFT JOIN projects p ON p.id = t.project_id WHERE t.id = ${task}`),
          (t) => {
            if (t === null || t.telemetry === 0) return null
            const key = t.key ?? ""
            return {
              profile: t.name,
              project_id: t.project_id ?? "",
              project_key: key,
              task_id: t.id,
              task_key: key === "" ? "" : `${key}-${t.number}`,
              task_title: t.telemetry_titles === 0 ? "" : t.title,
            }
          },
        ),
      profile: (id: ProfileId) =>
        Effect.map(readProfile(sql`SELECT name, telemetry, telemetry_titles, claude_config_ids FROM profiles WHERE id = ${id}`), (p) =>
          p === null || p.telemetry === 0 ? null : { name: p.name, titles: p.telemetry_titles !== 0, configs: p.claude_config_ids },
        ),
      profileWithConfig: (config: string) =>
        firstField("id")(sql<{ readonly id: string }>`SELECT p.id FROM profiles p WHERE p.telemetry = 1
            AND EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) j WHERE j.value = ${config}) ORDER BY p.created_at, p.rowid LIMIT 1`),
      runTask: (run: RunId) => firstField("task_id")(sql<{ readonly task_id: TaskId }>`SELECT task_id FROM runs WHERE id = ${run}`),
      counts: Effect.all(
        {
          attention: countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE status = 'needs_attention'`),
          running: countOf(sql`SELECT COUNT(*) AS n FROM runs WHERE status != 'exited'`),
        },
        { concurrency: 1 },
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
