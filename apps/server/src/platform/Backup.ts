import { Context, DateTime, Effect, FileSystem, Layer } from "effect"
import { SqlClient } from "effect/sql"
import { DataDir } from "./DataDir.ts"
import { ServerConfig } from "./ServerConfig.ts"
import { StartupError } from "./StartupError.ts"
import { StartupProgress } from "./StartupProgress.ts"

export const KEEP = 2
const fileName = (name: string) => name.replaceAll(/[^A-Za-z0-9.-]/g, "_")

export class Backup extends Context.Service<Backup>()("huntaway-server/platform/Backup", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const fs = yield* FileSystem.FileSystem
    const dataDir = yield* DataDir
    const config = yield* ServerConfig

    const prune = Effect.gen(function* () {
      const backups = (yield* fs.readDirectory(dataDir.backups)).filter((n) => n.startsWith("board-") && n.endsWith(".db")).toSorted()
      const byTime = backups.toSorted((a, b) => a.slice(-24).localeCompare(b.slice(-24)))
      yield* Effect.forEach(byTime.slice(0, Math.max(0, byTime.length - KEEP)), (name) => fs.remove(`${dataDir.backups}/${name}`), {
        concurrency: 1,
        discard: true,
      })
    })

    const beforeMigrate = Effect.fn("Backup.beforeMigrate")(function* (from: string, to: string) {
      const stamp = DateTime.formatIso(yield* DateTime.now)
        .slice(0, 19)
        .replaceAll(":", "-")
      const target = `${dataDir.backups}/board-${fileName(from)}-to-${fileName(to)}-${stamp}Z.db`
      const made = yield* Effect.gen(function* () {
        yield* fs.makeDirectory(dataDir.backups, { recursive: true, mode: 0o700 })
        const size = yield* sql<{
          readonly n: number
        }>`SELECT (page_count - freelist_count) * page_size AS n FROM pragma_page_count, pragma_freelist_count, pragma_page_size`
        yield* (yield* StartupProgress)({ step: "backup", done: 0, total: size[0]?.n ?? 0, file: target })
        yield* sql`VACUUM INTO ${target}`
        yield* fs.chmod(target, 0o600)
        yield* prune
      }).pipe(Effect.result)
      if (made._tag === "Success") return yield* Effect.logInfo(`backed the database up to ${target}`)
      const why = String(made.failure)
      if (config.skipDbBackup) return yield* Effect.logWarning(`couldn't back the database up before migrating, going on (--skip-db-backup): ${why}`)
      return yield* new StartupError({
        reason: `couldn't back the database up to ${dataDir.backups} before migrating it (${why}); start with --skip-db-backup to go on without one`,
      })
    })
    return { beforeMigrate }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
