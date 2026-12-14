import { Context, Effect, Layer, Option, Redacted, Schema } from "effect"
import { firstRow } from "./columns.ts"
import { Db } from "./Db.ts"

const readRow = firstRow(Schema.Struct({ value: Schema.String }))

export class Secrets extends Context.Service<Secrets>()("huntaway-server/platform/Secrets", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const get = (name: string) =>
      Effect.map(
        readRow(sql`SELECT value FROM settings WHERE key = ${name}`),
        Option.map((r) => Redacted.make(r.value, { label: name })),
      )
    const getOrMake = <E, R>(name: string, make: Effect.Effect<string, E, R>) =>
      Effect.flatMap(get(name), (found) =>
        Option.isSome(found)
          ? Effect.succeed(found.value)
          : Effect.flatMap(make, (value) =>
              sql`INSERT INTO settings (key, value) VALUES (${name}, ${value}) ON CONFLICT(key) DO NOTHING`.pipe(
                Effect.orDie,
                Effect.andThen(get(name)),
                Effect.map(Option.getOrElse(() => Redacted.make(value, { label: name }))),
              ),
            ),
      )
    return { get, getOrMake }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
