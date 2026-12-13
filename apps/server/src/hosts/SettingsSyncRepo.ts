import { Context, Effect, Layer, Schema } from "effect"
import { SyncLost } from "@huntaway/contracts"
import type { SyncEntry } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { exec, NullableText, rowsOf } from "../platform/columns.ts"
import { canon, parseJson } from "./settingsSync/merge.ts"

export interface SyncRow extends SyncEntry {
  readonly seen: string | null
}

export const SettingVersionRow = Schema.Struct({
  name: Schema.String,
  value: Schema.String,
  vv: Schema.String,
  changed_at: Schema.String,
  changed_by: Schema.String,
  lost: Schema.String,
  seen: NullableText,
  since: Schema.String,
})

const isCounters = Schema.is(Schema.Record(Schema.String, Schema.Int))
const isLost = Schema.is(Schema.Array(SyncLost))
const readRows = rowsOf(SettingVersionRow)

const rowOf = (r: typeof SettingVersionRow.Type): SyncRow | null => {
  const vv = parseJson(r.vv)
  const lost = parseJson(r.lost)
  if (!isCounters(vv) || !isLost(lost)) return null
  return { name: r.name, value: parseJson(r.value), vv, changed_at: r.changed_at, changed_by: r.changed_by, since: r.since, lost, seen: r.seen }
}

export class SettingsSyncRepo extends Context.Service<SettingsSyncRepo>()("huntaway-server/hosts/SettingsSyncRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      all: Effect.gen(function* () {
        const out = new Map<string, SyncRow>()
        for (const r of yield* readRows(sql`SELECT name, value, vv, changed_at, changed_by, lost, seen, since FROM setting_versions ORDER BY name`)) {
          const row = rowOf(r)
          if (row === null) yield* Effect.logWarning(`settings sync: dropping the entry for ${r.name}, which can't be read`)
          else out.set(row.name, row)
        }
        return out
      }),
      put: (r: SyncRow) =>
        exec(sql`INSERT INTO setting_versions (name, value, vv, changed_at, changed_by, lost, seen, since)
          VALUES (${r.name}, ${canon(r.value)}, ${canon(r.vv)}, ${r.changed_at}, ${r.changed_by}, ${canon(r.lost)}, ${r.seen}, ${r.since})
          ON CONFLICT (name) DO UPDATE SET value = excluded.value, vv = excluded.vv, changed_at = excluded.changed_at,
            changed_by = excluded.changed_by, lost = excluded.lost, seen = excluded.seen, since = excluded.since`),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
