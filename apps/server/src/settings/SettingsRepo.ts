import { Context, Effect, Layer, Schema } from "effect"
import { countOf, exec, firstField, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"

export const SettingRow = Schema.Struct({ key: Schema.String, value: Schema.String })
const readAll = rowsOf(SettingRow)

export class SettingsRepo extends Context.Service<SettingsRepo>()("huntaway-server/settings/SettingsRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      all: Effect.map(readAll(sql`SELECT key, value FROM settings`), (rows): ReadonlyMap<string, string> => new Map(rows.map((r) => [r.key, r.value]))),
      get: (key: string) => firstField("value")(sql<{ readonly value: string }>`SELECT value FROM settings WHERE key = ${key}`),
      set: (key: string, value: string | null) => {
        const text = value?.trim() ?? ""
        return exec(
          text === ""
            ? sql`DELETE FROM settings WHERE key = ${key}`
            : sql`INSERT INTO settings (key, value) VALUES (${key}, ${text}) ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
        )
      },
      linkExists: (id: string) => Effect.map(countOf(sql`SELECT COUNT(*) AS n FROM links WHERE id = ${id}`), (n) => n > 0),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
