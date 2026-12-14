import { SqliteClient } from "@effect/sql-sqlite-node"
import { Config, Console, DateTime, Effect, FileSystem, Layer, Option, Redacted, Result, Schema } from "effect"
import { FetchHttpClient } from "effect/http"
import type { HttpClient } from "effect/http"
import { SqlClient } from "effect/sql"
import { VERSION } from "../platform/ServerConfig.ts"
import { collect } from "../platform/telemetry/backfill.ts"
import { chTime, query, splitUrl, statements } from "../platform/telemetry/clickhouse.ts"
import type { ClickHouseError, Target } from "../platform/telemetry/clickhouse.ts"
import { SCHEMA, TABLES } from "../platform/telemetry/schema.ts"
import { CliExit, cliFail, resolveDataDir, usingLayer } from "./common.ts"

const fail = (command: string, message: string) => cliFail(`huntaway telemetry ${command}`, message)
const hintOf = (e: ClickHouseError) => (e.code === 60 || e.code === 81 ? " (run `huntaway telemetry init` with an admin login)" : "")
const withHttp = <A, E>(effect: Effect.Effect<A, E, HttpClient.HttpClient>) => usingLayer(FetchHttpClient.layer)(effect)

const targetOf = Effect.fnUntraced(function* (command: string, raw: string) {
  const parsed = splitUrl(raw)
  if (Result.isFailure(parsed)) return yield* fail(command, parsed.failure)
  const u = parsed.success
  const fromEnv = yield* Config.String("HUNTAWAY_TELEMETRY_PASSWORD").pipe(Config.withDefault(""))
  const target: Target = { url: u.url, database: u.database ?? "huntaway", user: u.user, password: Redacted.make(u.password || fromEnv) }
  return target
})

const required = (command: string, url: Option.Option<string>) =>
  Option.isSome(url) ? targetOf(command, url.value) : fail(command, "give ClickHouse's address with --url")

export const init = Effect.fn("telemetry.init")(function* (url: Option.Option<string>) {
  const t = yield* required("init", url)
  if (!/^[A-Za-z_]\w*$/.test(t.database)) return yield* fail("init", `"${t.database}" isn't a ClickHouse database name`)
  const have = yield* withHttp(
    Effect.gen(function* () {
      yield* query(t, `CREATE DATABASE IF NOT EXISTS ${t.database}`, { inDatabase: false })
      for (const st of statements(SCHEMA)) yield* query(t, st)
      return (yield* query(t, "SELECT name FROM system.tables WHERE database = currentDatabase() ORDER BY name FORMAT TSV")).split("\n").filter(Boolean)
    }),
  ).pipe(Effect.catch((e) => fail("init", `${e.reason}${hintOf(e)}`)))
  const missing = TABLES.filter((x) => !have.includes(x))
  if (missing.length > 0) return yield* fail("init", `these tables still aren't there: ${missing.join(", ")}`)
  yield* Console.log(`${t.url}: database ${t.database} has ${TABLES.join(", ")}.`)
  return yield* Console.log(`Each host writes with a login of its own that can only insert, e.g.:
  CREATE USER huntaway_<host> IDENTIFIED BY '…' HOST IP '192.168.0.0/16';
  GRANT INSERT ON ${t.database}.* TO huntaway_<host>;
and is set up on its Settings page (Telemetry), or with --telemetry-url.`)
})

export const test = Effect.fn("telemetry.test")(function* (url: Option.Option<string>) {
  const t = yield* required("test", url)
  let failed = 0
  for (const table of TABLES) {
    const r = yield* withHttp(query(t, `INSERT INTO ${table} FORMAT JSONEachRow`, { body: "" })).pipe(Effect.result)
    if (Result.isSuccess(r)) yield* Console.log(`${table}: ok`)
    else {
      failed++
      yield* Console.log(`${table}: ${r.failure.reason}${hintOf(r.failure)}`)
    }
  }
  return failed > 0 ? yield* new CliExit({ code: 1 }) : undefined
})

const encodeJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))

export const backfill = Effect.fn("telemetry.backfill")(function* (dataDirFlag: Option.Option<string>, url: Option.Option<string>, dryRun: boolean) {
  const fs = yield* FileSystem.FileSystem
  const dir = yield* resolveDataDir(dataDirFlag)
  const file = `${dir}/board.db`
  if (!(yield* fs.exists(file).pipe(Effect.orElseSucceed(() => false)))) return yield* fail("backfill", `no board database in ${dir} (give --data-dir)`)
  const hostId = (yield* fs.readFileString(`${dir}/host_id`).pipe(Effect.orElseSucceed(() => ""))).trim()
  if (hostId === "") return yield* fail("backfill", `${dir} has no host_id: is it a board's data folder?`)
  const name = (yield* Config.String("HUNTAWAY_NAME").pipe(Config.withDefault(""))).trim()
  const hostName = name || (yield* fs.readFileString("/proc/sys/kernel/hostname").pipe(Effect.orElseSucceed(() => "host"))).trim()

  return yield* Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const setting = (key: string) =>
      sql.unsafe<{ readonly value: string }>("SELECT value FROM settings WHERE key = ?", [key]).pipe(
        Effect.map((rows) => rows[0]?.value ?? null),
        Effect.orDie,
      )
    let target: Target | null = Option.isSome(url) ? yield* targetOf("backfill", url.value) : null
    const saved = yield* setting("telemetry_url")
    if (target === null && saved !== null)
      target = {
        url: saved,
        database: (yield* setting("telemetry_database")) ?? "huntaway",
        user: (yield* setting("telemetry_user")) ?? "",
        password: Redacted.make((yield* setting("telemetry_password")) ?? ""),
      }
    if (target === null && !dryRun) return yield* fail("backfill", "this host has no ClickHouse set up (Settings → the host → Telemetry): give one with --url")
    const until = (yield* setting("telemetry_since")) ?? DateTime.formatIso(yield* DateTime.now)
    const batches = yield* collect(until)
    let total = 0
    const kinds = new Map<string, number>()
    for (const b of batches) {
      total += b.rows.length
      for (const r of b.rows) kinds.set(String(r["event"]), (kinds.get(String(r["event"])) ?? 0) + 1)
      if (dryRun || target === null) continue
      const body = yield* Effect.forEach(
        b.rows,
        (r) => encodeJson({ ...r, host_id: hostId, host_name: hostName, version: VERSION, ts: chTime(typeof r["ts"] === "string" ? r["ts"] : "") }),
        { concurrency: 1 },
      ).pipe(Effect.orDie)
      yield* withHttp(
        query(target, `INSERT INTO ${b.table} FORMAT JSONEachRow`, {
          body: body.join("\n"),
          settings: { input_format_skip_unknown_fields: 1, date_time_input_format: "best_effort", insert_deduplication_token: `backfill:${hostId}:${b.key}` },
          timeout: "120 seconds",
        }),
      ).pipe(Effect.catch((e) => fail("backfill", `${e.reason}${hintOf(e)}`)))
    }
    const list = [...kinds].map(([k, n]) => `${n} ${k}`).join(", ")
    return yield* Console.log(`${dryRun ? "Would send" : "Sent"} ${total} rows from before ${until}: ${list || "nothing"}.`)
  }).pipe(usingLayer(Layer.orDie(SqliteClient.layer({ filename: file, readonly: true }))))
})
