import { SqliteClient } from "@effect/sql-sqlite-node"
import { Context, DateTime, Effect, FileSystem, Layer, Option, Redacted, Schema } from "effect"
import { Base64 } from "effect/encoding"
import { SqlClient } from "effect/sql"
import { PluginError, PluginHost, PluginImport } from "@huntaway/plugin"
import type { Plugin, PluginHostShape, PluginImportShape, PluginParts } from "@huntaway/plugin"
import { Board } from "./wire.ts"

// HE-141, R7.13: starting one plugin as the TS server does (apps/server/src/plugins/start.ts and host.ts, line for line
// where they touch the plugin's folder and database, so a data folder moves between the two hosts): its folder, its own
// SQLite database brought up to date with its migrations (recorded in the database's own `migrations` table), then its
// `make`, with its services. The board's services (`PluginHost`) are the Rust server's, asked over the wire; the
// plugin's secrets are in its own database (`huntaway_secrets`), as on the TS server.

/** The table a plugin's secrets are kept in, in its own database (the board's, not the plugin's: it isn't migrated by it). */
export const SECRETS_TABLE = "huntaway_secrets"

/** Where a plugin's things are: `<data>/plugins/<id>/`, its database `plugin.db` and its files `files/`. */
export const pluginPaths = (root: string, id: string) => {
  const dir = `${root}/plugins/${id}`
  return { dir, database: `${dir}/plugin.db`, files: `${dir}/files` }
}

/** What the server tells the host of itself as it starts it. */
export interface HostFacts {
  readonly root: string
  readonly hostId: string
  readonly hostName: string
}

const Names = Schema.Array(Schema.Struct({ name: Schema.String }))
const decodeNames = Schema.decodeUnknownEffect(Names)
const SecretRow = Schema.Struct({ value: Schema.String })
const decodeSecrets = Schema.decodeUnknownEffect(Schema.Array(SecretRow))

const Profile = Schema.Struct({ id: Schema.String, name: Schema.String })
const Project = Schema.Struct({ id: Schema.String, key: Schema.String, name: Schema.String, profile_id: Schema.String, repo_path: Schema.String })
const Task = Schema.Struct({
  id: Schema.String,
  key: Schema.String,
  title: Schema.String,
  kind: Schema.String,
  status: Schema.String,
  profile_id: Schema.String,
  project_id: Schema.NullOr(Schema.String),
})
const Rows = Schema.Array(Schema.Record(Schema.String, Schema.Unknown))
const Blob = Schema.Struct({ $blob: Schema.String })
const isBlob = Schema.is(Blob)

/** A row of the board's as the server sends it (a BLOB as `{ $blob: <base64> }`), as SQLite gives it here. */
const asRow = (row: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> =>
  Object.fromEntries(
    Object.entries(row).map(([k, v]) => {
      if (!isBlob(v)) return [k, v]
      const bytes = Base64.decode(v.$blob)
      return [k, bytes._tag === "Success" ? bytes.success : v]
    }),
  )

/** A secret's profile key: '' for the plugin's own. */
const key = (profile: string | null) => profile ?? ""

/** The board's services for `plugin`, over the wire (`host.ts`'s `makeHosts`). */
export const makeHost = Effect.fnUntraced(function* (facts: HostFacts, plugin: string, filesDir: string, sql: SqlClient.SqlClient) {
  const board = yield* Board
  /** A service that can't fail but over the wire: its failure is a defect. */
  const sure = <S extends Schema.Top & { readonly DecodingServices: never }>(method: string, params: unknown, schema: S) =>
    Effect.orDie(board.ask(method, params, schema))
  const boardUrl = sure("boardUrl", {}, Schema.String)
  const host: PluginHostShape = {
    plugin,
    hostId: facts.hostId,
    hostName: facts.hostName,
    filesDir,
    boardUrl,
    pageUrl: (path) => Effect.map(boardUrl, (url) => `${url}/${plugin}/${path.replace(/^\/+/, "")}`),
    profiles: sure("profiles", {}, Schema.Array(Profile)),
    profile: (id) => sure("profile", { id }, Schema.NullOr(Profile)),
    task: (ref) => sure("task", { ref }, Schema.NullOr(Task)),
    project: (id) => sure("project", { id }, Schema.NullOr(Project)),
    sendToTask: (task, text) => Effect.asVoid(board.ask("sendToTask", { task, text }, Schema.Unknown)),
    emit: (event) =>
      sure(
        "emit",
        { plugin, topic: event.topic, profile_id: event.profile_id ?? null, data: event.data ?? null, reload: event.reload === true },
        Schema.Unknown,
      ).pipe(Effect.asVoid),
    secrets: {
      get: (profile, name) =>
        sql`SELECT value FROM ${sql(SECRETS_TABLE)} WHERE profile_id = ${key(profile)} AND name = ${name}`.pipe(
          Effect.flatMap(decodeSecrets),
          Effect.orDie,
          Effect.map((rows) => Option.map(Option.fromNullishOr(rows[0]), (r) => Redacted.make(r.value, { label: `${plugin}:${name}` }))),
        ),
      set: (profile, name, value) =>
        sql`INSERT INTO ${sql(SECRETS_TABLE)} (profile_id, name, value) VALUES (${key(profile)}, ${name}, ${Redacted.isRedacted(value) ? Redacted.value(value) : value})
          ON CONFLICT (profile_id, name) DO UPDATE SET value = excluded.value`.pipe(Effect.orDie, Effect.asVoid),
      remove: (profile, name) => sql`DELETE FROM ${sql(SECRETS_TABLE)} WHERE profile_id = ${key(profile)} AND name = ${name}`.pipe(Effect.orDie, Effect.asVoid),
    },
  }
  return host
})

/** Reading the board's tables the server lists for the plugin (`IMPORTABLE`, which the server holds), for its migrations. */
export const makeImporter = Effect.fnUntraced(function* (plugin: string) {
  const board = yield* Board
  const tables = yield* Effect.orDie(board.ask("importable", { plugin }, Schema.Array(Schema.String)))
  const importer: PluginImportShape = {
    tables,
    rows: (table) => Effect.map(board.ask("importRows", { plugin, table }, Rows), (rows) => rows.map(asRow)),
  }
  return importer
})

/**
 * Brings a plugin's database up to its migrations: each not yet recorded in `migrations`, in the order the plugin gives
 * them, in a transaction with its record. One recorded that the plugin no longer has (a newer build's) is left alone.
 */
export const migrate = Effect.fn("PluginHost.migrate")(function* (plugin: Plugin, sql: SqlClient.SqlClient, importer: PluginImportShape) {
  yield* sql`CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT`
  yield* sql`CREATE TABLE IF NOT EXISTS ${sql(SECRETS_TABLE)} (
    profile_id TEXT NOT NULL,
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (profile_id, name)
  ) STRICT`
  const all = plugin.migrations ?? []
  const names = all.map((m) => m.name)
  const twice = names.find((n, i) => names.indexOf(n) !== i)
  if (twice !== undefined) return yield* PluginError.failed(`migration ${twice} is listed twice`)
  const applied = new Set((yield* Effect.orDie(decodeNames(yield* sql`SELECT name FROM migrations`))).map((r) => r.name))
  for (const m of all) {
    if (applied.has(m.name)) continue
    yield* sql.withTransaction(
      Effect.gen(function* () {
        yield* m.run
        yield* sql`INSERT INTO migrations (name, applied_at) VALUES (${m.name}, ${DateTime.formatIso(yield* DateTime.now)})`
      }).pipe(Effect.provideService(SqlClient.SqlClient, sql), Effect.provideService(PluginImport, importer)),
    )
    yield* Effect.logInfo(`plugin ${plugin.id}: applied migration ${m.name}`)
  }
  return undefined
})

/** Opens a plugin's database (for the host's lifetime), migrates it and builds the plugin. */
export const start = Effect.fn("PluginHost.start")(function* (plugin: Plugin, facts: HostFacts) {
  const fs = yield* FileSystem.FileSystem
  const paths = pluginPaths(facts.root, plugin.id)
  yield* fs.makeDirectory(paths.files, { recursive: true, mode: 0o700 })
  yield* fs.chmod(paths.dir, 0o700)
  const context = yield* Layer.build(SqliteClient.layer({ filename: paths.database, busyTimeout: "5 seconds" }))
  const sql = Context.get(context, SqlClient.SqlClient)
  yield* sql`PRAGMA foreign_keys = ON`
  for (const file of [paths.database, `${paths.database}-wal`, `${paths.database}-shm`]) yield* fs.chmod(file, 0o600).pipe(Effect.ignore)
  yield* migrate(plugin, sql, yield* makeImporter(plugin.id))
  const host = yield* makeHost(facts, plugin.id, paths.files, sql)
  const parts: PluginParts = yield* plugin.make.pipe(Effect.provideService(SqlClient.SqlClient, sql), Effect.provideService(PluginHost, host))
  return parts
})
