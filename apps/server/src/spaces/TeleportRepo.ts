import { Context, Effect, Layer } from "effect"
import { TeleportImport } from "@huntaway/contracts"
import { exec, firstOrNull, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"

const rows = rowsOf(TeleportImport)
const one = firstOrNull(TeleportImport)

export class TeleportRepo extends Context.Service<TeleportRepo>()("huntaway-server/spaces/TeleportRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      add: (row: TeleportImport) => exec(sql`INSERT INTO space_teleports ${sql.insert(row)}`),
      forSpace: (id: string) => rows(sql`SELECT * FROM space_teleports WHERE space_id = ${id} ORDER BY created_at DESC`),
      get: (id: string) => one(sql`SELECT * FROM space_teleports WHERE import_id = ${id}`),
      remove: (id: string) => exec(sql`DELETE FROM space_teleports WHERE import_id = ${id}`),
      removeSpace: (id: string) => exec(sql`DELETE FROM space_teleports WHERE space_id = ${id}`),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
