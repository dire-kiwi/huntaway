import { Context, Effect, Layer, Schema } from "effect"
import { DeviceId, Timestamp } from "@huntaway/contracts"
import type { Device } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { exec, firstOrNull, NullableTime, rowsOf } from "../platform/columns.ts"

const DeviceRow = Schema.Struct({ id: DeviceId, name: Schema.String, token_hash: Schema.String, created_at: Timestamp, last_used_at: NullableTime })
export interface StoredDevice extends Device {
  readonly token_hash: string
}

const readAll = rowsOf(DeviceRow)
const readOne = firstOrNull(DeviceRow)

export class DeviceRepo extends Context.Service<DeviceRepo>()("huntaway-server/hosts/DeviceRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: readAll(sql`SELECT * FROM device_tokens ORDER BY created_at, id`),
      get: (id: DeviceId) => readOne(sql`SELECT * FROM device_tokens WHERE id = ${id}`),
      insert: (d: StoredDevice) =>
        exec(
          sql`INSERT INTO device_tokens ${sql.insert({ id: d.id, name: d.name, token_hash: d.token_hash, created_at: d.created_at, last_used_at: d.last_used_at })}`,
        ),
      touch: (id: DeviceId, at: Timestamp) => exec(sql`UPDATE device_tokens SET last_used_at = ${at} WHERE id = ${id}`),
      delete: (id: DeviceId) => Effect.orDie(Effect.map(sql`DELETE FROM device_tokens WHERE id = ${id} RETURNING id`, (rows) => rows.length > 0)),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
