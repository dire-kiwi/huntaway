import { DateTime, Effect, Option, Schema, SchemaTransformation } from "effect"
import { Timestamp } from "@huntaway/contracts"

export const Bit = Schema.Finite.pipe(
  Schema.decodeTo(Schema.Boolean, SchemaTransformation.transform<boolean, number>({ decode: (n) => n !== 0, encode: (b) => (b ? 1 : 0) })),
)

export const NullableBit = Schema.NullOr(Bit)
export const NullableText = Schema.NullOr(Schema.String)
export const NullableTime = Schema.NullOr(Timestamp)

/** Lenient JSON TEXT column: null, invalid JSON, or schema mismatch decodes as `fallback`. */
export const JsonColumn = <S extends Schema.Codec<unknown, unknown>>(schema: S, fallback: S["Type"]) => {
  const read = Schema.NullOr(Schema.fromJsonString(schema)).pipe(
    Schema.decodeTo(
      Schema.toType(schema),
      SchemaTransformation.transform<S["Type"], S["Type"] | null>({ decode: (value) => value ?? fallback, encode: (value) => value }),
    ),
  )
  return Schema.catchDecoding<typeof read>(() => Effect.succeedSome(fallback))(read)
}

export const NullableJsonColumn = <S extends Schema.Codec<unknown, unknown>>(schema: S) => {
  const read = Schema.NullOr(Schema.fromJsonString(schema))
  return Schema.catchDecoding<typeof read>(() => Effect.succeedSome(null))(read)
}

const encodeJsonText = Schema.encodeResult(Schema.fromJsonString(Schema.Unknown))

/** Synchronous JSON text encoding (used on the follower's hot path). */
export const toJson = (value: unknown): Effect.Effect<string> => Effect.suspend(() => Effect.orDie(Effect.fromResult(encodeJsonText(value))))

/** Pre-compiled row array decoder (build at module scope to avoid per-call decoder creation). */
export const rowsOf = <S extends Schema.ConstraintDecoder<unknown>>(Result: S) => {
  const decode = Schema.decodeUnknownResult(Schema.Array(Result))
  return <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>): Effect.Effect<ReadonlyArray<S["Type"]>> =>
    Effect.orDie(Effect.flatMap(statement, (rows) => Effect.fromResult(decode(rows))))
}

export const firstRow = <S extends Schema.ConstraintDecoder<unknown>>(Result: S) => {
  const read = rowsOf(Result)
  return <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>): Effect.Effect<Option.Option<S["Type"]>> =>
    Effect.map(read(statement), (rows) => (rows[0] === undefined ? Option.none() : Option.some(rows[0])))
}

export const firstOrNull = <S extends Schema.ConstraintDecoder<unknown>>(Result: S) => {
  const read = rowsOf(Result)
  return <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>): Effect.Effect<S["Type"] | null> => Effect.map(read(statement), (rows) => rows[0] ?? null)
}

export const idList = <A>(Id: Schema.Decoder<A>) => {
  const read = rowsOf(Schema.Struct({ id: Id }))
  return <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>): Effect.Effect<ReadonlyArray<A>> =>
    Effect.map(read(statement), (rows) => rows.map((r) => r.id))
}

const decodeCount = rowsOf(Schema.Struct({ n: Schema.NullOr(Schema.Finite) }))

export const countOf = <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>): Effect.Effect<number> =>
  Effect.map(decodeCount(statement), (rows) => rows[0]?.n ?? 0)

export const firstField =
  <K extends string>(key: K) =>
  <T extends Readonly<Record<K, unknown>>, E>(statement: Effect.Effect<ReadonlyArray<T>, E>): Effect.Effect<T[K] | null> =>
    Effect.orDie(Effect.map(statement, (rows) => rows[0]?.[key] ?? null))

export const exec = <A, E>(statement: Effect.Effect<A, E>): Effect.Effect<void> => Effect.orDie(Effect.asVoid(statement))

export const nowTimestamp: Effect.Effect<Timestamp> = Effect.map(DateTime.now, (now) => Timestamp.make(DateTime.formatIso(now)))

export type ColumnValue = string | number | null

export const encodeColumns = (values: Readonly<Record<string, unknown>>): Effect.Effect<Record<string, ColumnValue>> =>
  Effect.gen(function* () {
    const out: Record<string, ColumnValue> = {}
    for (const [key, value] of Object.entries(values)) {
      if (value === undefined) continue
      if (value === null || typeof value === "string" || typeof value === "number") out[key] = value
      else if (typeof value === "boolean") out[key] = value ? 1 : 0
      else out[key] = yield* toJson(value)
    }
    return out
  })
