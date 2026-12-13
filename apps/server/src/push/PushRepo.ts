import { Context, Effect, Layer, Option, Schema } from "effect"
import { PushEventsPatch, PushKind, PushSubscriptionId, Timestamp } from "@huntaway/contracts"
import type { PushDevice, PushEvents } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { exec, firstOrNull, NullableText, NullableTime, rowsOf, toJson } from "../platform/columns.ts"
import { DEFAULT_EVENTS, MISSING_EVENTS, mergedEvents } from "./rules.ts"

export interface Subscription extends PushDevice {
  readonly p256dh: string
  readonly auth: string
}

export const SubscriptionRow = Schema.Struct({
  id: PushSubscriptionId,
  endpoint: Schema.String,
  kind: Schema.String,
  p256dh: Schema.String,
  auth: Schema.String,
  name: Schema.String,
  device_id: NullableText,
  events: Schema.String,
  created_at: Timestamp,
  last_sent_at: NullableTime,
  last_error: NullableText,
})

const decodeEvents = Schema.decodeUnknownOption(Schema.fromJsonString(PushEventsPatch))
const isKind = Schema.is(PushKind)
const readRows = rowsOf(SubscriptionRow)
const readOne = firstOrNull(SubscriptionRow)

export const storedEvents = (text: string): PushEvents =>
  Option.match(decodeEvents(text), { onNone: () => DEFAULT_EVENTS, onSome: (patch) => mergedEvents(MISSING_EVENTS, patch) })

const fromRow = (r: typeof SubscriptionRow.Type): Subscription => ({ ...r, kind: isKind(r.kind) ? r.kind : "web", events: storedEvents(r.events) })
const changed = <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>) => Effect.orDie(Effect.map(statement, (rows) => rows.length > 0))

export const shown = ({ p256dh: _p256dh, auth: _auth, ...device }: Subscription): PushDevice => device

export class PushRepo extends Context.Service<PushRepo>()("huntaway-server/push/PushRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: Effect.map(readRows(sql`SELECT * FROM push_subscriptions ORDER BY created_at, id`), (rows) => rows.map(fromRow)),
      get: (id: string) => Effect.map(readOne(sql`SELECT * FROM push_subscriptions WHERE id = ${id}`), (r) => (r === null ? null : fromRow(r))),
      byEndpoint: (endpoint: string) =>
        Effect.map(readOne(sql`SELECT * FROM push_subscriptions WHERE endpoint = ${endpoint}`), (r) => (r === null ? null : fromRow(r))),
      insert: (s: Omit<Subscription, "last_sent_at" | "last_error">) =>
        Effect.flatMap(toJson(s.events), (events) => exec(sql`INSERT INTO push_subscriptions ${sql.insert({ ...s, events })}`)),
      resubscribe: (id: PushSubscriptionId, keys: { readonly p256dh: string; readonly auth: string }, name: string, events: PushEvents | null) =>
        Effect.flatMap(events === null ? Effect.succeed(null) : toJson(events), (json) =>
          exec(sql`UPDATE push_subscriptions SET p256dh = ${keys.p256dh}, auth = ${keys.auth}, name = ${name},
            events = COALESCE(${json}, events), last_error = NULL WHERE id = ${id}`),
        ),
      setName: (id: PushSubscriptionId, name: string) => exec(sql`UPDATE push_subscriptions SET name = ${name} WHERE id = ${id}`),
      setEvents: (id: PushSubscriptionId, events: PushEvents) =>
        Effect.flatMap(toJson(events), (json) => exec(sql`UPDATE push_subscriptions SET events = ${json} WHERE id = ${id}`)),
      delete: (id: string) => changed(sql`DELETE FROM push_subscriptions WHERE id = ${id} RETURNING id`),
      sent: (id: PushSubscriptionId, endpoint: string, at: Timestamp) =>
        exec(sql`UPDATE push_subscriptions SET last_sent_at = ${at}, last_error = NULL WHERE id = ${id} AND endpoint = ${endpoint}`),
      failed: (id: PushSubscriptionId, endpoint: string, error: string) =>
        exec(sql`UPDATE push_subscriptions SET last_error = ${error} WHERE id = ${id} AND endpoint = ${endpoint}`),
      gone: (id: PushSubscriptionId, endpoint: string) => changed(sql`DELETE FROM push_subscriptions WHERE id = ${id} AND endpoint = ${endpoint} RETURNING id`),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
