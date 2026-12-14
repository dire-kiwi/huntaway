import { Clock, Context, Effect, Layer, Ref } from "effect"
import { Mac } from "effect/crypto"
import { AutomationRepo } from "./AutomationRepo.ts"
import { Automations } from "./Automations.ts"
import { parseDelivery } from "./delivery.ts"
import { RATE_PER_MINUTE } from "./model.ts"

export interface WebhookAnswer {
  readonly status: number
  readonly body: Readonly<Record<string, unknown>>
}

const STATUS: Readonly<Record<string, number>> = { rejected: 401, skipped: 409, failed: 500, duplicate: 200 }
const notFound: WebhookAnswer = { status: 404, body: { error: "no such webhook" } }
const encoder = new TextEncoder()

export class Webhooks extends Context.Service<Webhooks>()("huntaway-server/automations/Webhooks", {
  make: Effect.gen(function* () {
    const repo = yield* AutomationRepo
    const automations = yield* Automations
    const recent = yield* Ref.make<ReadonlyMap<string, ReadonlyArray<number>>>(new Map())

    const allow = (bucket: string) =>
      Effect.flatMap(Clock.currentTimeMillis, (now) =>
        Ref.modify(recent, (all): readonly [boolean, ReadonlyMap<string, ReadonlyArray<number>>] => {
          const next = new Map<string, ReadonlyArray<number>>()
          for (const [k, times] of all) {
            const kept = times.filter((t) => now - t <= 60_000)
            if (kept.length > 0) next.set(k, kept)
          }
          const times = next.get(bucket) ?? []
          if (times.length >= RATE_PER_MINUTE) return [false, next]
          next.set(bucket, [...times, now])
          return [true, next]
        }),
      )

    const deliver = Effect.fn("Webhooks.deliver")(function* (
      id: string,
      token: string,
      headers: Readonly<Record<string, string | undefined>>,
      query: string | null,
      body: Uint8Array,
    ) {
      const a = yield* repo.get(id)
      if (a === null || a.trigger.kind !== "webhook" || !Mac.timingSafeEqual(encoder.encode(a.token), encoder.encode(token))) return notFound
      const signature = headers["x-hub-signature-256"] ?? null
      const genuine = !a.secret || (yield* automations.signed(a.secret, body, signature))
      if (!(yield* allow(genuine ? a.id : `${a.id}:unsigned`))) {
        return { status: 429, body: { error: `too many deliveries: at most ${RATE_PER_MINUTE} a minute` } } satisfies WebhookAnswer
      }
      return yield* automations.receive(a, parseDelivery(headers, query, body), { body, signature }).pipe(
        Effect.map((run): WebhookAnswer => ({
          status: STATUS[run.status] ?? 202,
          body: {
            run: run.id,
            status: run.status,
            detail: run.status === "failed" ? "the automation's action failed: see its deliveries on the board" : run.detail,
          },
        })),
        Effect.catchTag("TooManyWaiting", (e) => Effect.succeed<WebhookAnswer>({ status: 429, body: { error: e.reason } })),
        Effect.catchDefect((defect) =>
          Effect.as(Effect.logWarning(`webhook delivery to automation ${a.id}`, defect), { status: 500, body: { error: "the delivery couldn't be taken" } }),
        ),
      )
    })

    return { deliver }
  }),
}) {
  static readonly layer = Layer.effect(Webhooks, Webhooks.make)
}
