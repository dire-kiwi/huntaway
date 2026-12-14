import { SqliteClient } from "@effect/sql-sqlite-node"
import { Context, Effect, FileSystem, Layer } from "effect"
import { SqlClient } from "effect/sql"
import { DataDir } from "./DataDir.ts"

export class Db extends Context.Service<Db>()("huntaway-server/platform/Db", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`PRAGMA foreign_keys = ON`.pipe(Effect.orDie)
    yield* sql`PRAGMA synchronous = NORMAL`.pipe(Effect.orDie)
    yield* sql`PRAGMA journal_size_limit = 33554432`.pipe(Effect.orDie)
    const tx = <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
      sql.withTransaction(effect).pipe(Effect.catchTag("SqlError", (e) => Effect.die(e)))
    return { tx, sql }
  }),
}) {
  static readonly layerOver = Layer.effect(this, this.make)

  static readonly layer = Layer.unwrap(
    Effect.gen(function* () {
      const dataDir = yield* DataDir
      const client = Layer.orDie(SqliteClient.layer({ filename: dataDir.database, busyTimeout: "5 seconds" }))
      const privateFiles = Layer.effectDiscard(
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem
          for (const file of [dataDir.database, `${dataDir.database}-wal`, `${dataDir.database}-shm`]) yield* fs.chmod(file, 0o600).pipe(Effect.ignore)
        }),
      )
      return Layer.provideMerge(Layer.merge(Db.layerOver, privateFiles), client)
    }),
  )

  static readonly layerMemory = Layer.provideMerge(Db.layerOver, Layer.orDie(SqliteClient.layer({ filename: ":memory:" })))
}

export type DbShape = (typeof Db)["Service"]
