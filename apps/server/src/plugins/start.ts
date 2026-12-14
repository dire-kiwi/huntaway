import { SqliteClient } from "@effect/sql-sqlite-node"
import { Context, DateTime, Effect, FileSystem, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { SqlError } from "effect/sql"
import { PluginError, PluginHost, PluginImport } from "@huntaway/plugin"
import type { Plugin, PluginHostShape, PluginImportShape, PluginParts } from "@huntaway/plugin"
import { SECRETS_TABLE } from "./host.ts"

export const IMPORTABLE: Readonly<Record<string, ReadonlyArray<string>>> = {
  docs: [
    "docs",
    "doc_versions",
    "doc_pages",
    "doc_labels",
    "doc_images",
    "doc_version_images",
    "doc_comments",
    "docs_site_clients",
    "docs_site_connections",
    "docs_site_published",
  ],
}

export const pluginPaths = (root: string, id: string) => {
  const dir = `${root}/plugins/${id}`
  return { dir, database: `${dir}/plugin.db`, files: `${dir}/files` }
}

const Names = Schema.Array(Schema.Struct({ name: Schema.String }))
const decodeNames = Schema.decodeUnknownEffect(Names)

export const migrate = Effect.fn("Plugins.migrate")(function* (plugin: Plugin, sql: SqlClient.SqlClient, importer: PluginImportShape) {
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
  const now: Array<string> = []
  for (const m of all) {
    if (applied.has(m.name)) continue
    yield* sql.withTransaction(
      Effect.gen(function* () {
        yield* m.run
        yield* sql`INSERT INTO migrations (name, applied_at) VALUES (${m.name}, ${DateTime.formatIso(yield* DateTime.now)})`
      }).pipe(Effect.provideService(SqlClient.SqlClient, sql), Effect.provideService(PluginImport, importer)),
    )
    yield* Effect.logInfo(`plugin ${plugin.id}: applied migration ${m.name}`)
    now.push(m.name)
  }
  return now
})

export interface StartDeps {
  readonly root: string
  readonly host: (plugin: string, filesDir: string, sql: SqlClient.SqlClient) => PluginHostShape
  readonly importer: (plugin: string) => PluginImportShape
}

export const start = Effect.fn("Plugins.start")(function* (plugin: Plugin, deps: StartDeps) {
  const fs = yield* FileSystem.FileSystem
  const paths = pluginPaths(deps.root, plugin.id)
  yield* fs.makeDirectory(paths.files, { recursive: true, mode: 0o700 })
  yield* fs.chmod(paths.dir, 0o700)
  const context = yield* Layer.build(SqliteClient.layer({ filename: paths.database, busyTimeout: "5 seconds" }))
  const sql = Context.get(context, SqlClient.SqlClient)
  yield* sql`PRAGMA foreign_keys = ON`
  for (const file of [paths.database, `${paths.database}-wal`, `${paths.database}-shm`]) yield* fs.chmod(file, 0o600).pipe(Effect.ignore)
  yield* migrate(plugin, sql, deps.importer(plugin.id))
  const parts: PluginParts = yield* plugin.make.pipe(
    Effect.provideService(SqlClient.SqlClient, sql),
    Effect.provideService(PluginHost, deps.host(plugin.id, paths.files, sql)),
  )
  return parts
})

export const startMessage = (e: SqlError.SqlError | PluginError | { readonly message: string }): string => e.message
