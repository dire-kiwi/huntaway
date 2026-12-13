import { Effect, Predicate, Schema } from "effect"
import { HttpClient } from "effect/http"

export class NotHuntaway extends Schema.TaggedError<NotHuntaway, { readonly brand: unique symbol }>()("NotHuntaway", { message: Schema.String }) {}

export const refused = (error: unknown): boolean => {
  let at: unknown = error
  for (let depth = 0; depth < 8 && Predicate.isObject(at); depth++) {
    if (Predicate.hasProperty(at, "code") && at.code === "ECONNREFUSED") return true
    if (Predicate.hasProperty(at, "errors") && Array.isArray(at.errors) && at.errors.length > 0 && at.errors.every(refused)) return true
    at = Predicate.hasProperty(at, "cause") ? at.cause : Predicate.hasProperty(at, "reason") ? at.reason : undefined
  }
  return false
}

const probe = (url: string) =>
  Effect.flatMap(HttpClient.HttpClient, (client) =>
    client.get(url).pipe(
      Effect.map((r) => (r.status >= 200 && r.status < 300 ? ("up" as const) : ("other" as const))),
      Effect.timeoutOrElse({ duration: "1 second", orElse: () => Effect.succeed("other" as const) }),
      Effect.catch((e) => Effect.succeed(refused(e) ? ("refused" as const) : ("other" as const))),
    ),
  )

export const healthy = Effect.fn("healthy")(function* (base: string, port: number, tries = 10) {
  for (let i = 0; ; i++) {
    const answer = yield* probe(`${base}/api/health`)
    if (answer === "up") return true
    if (answer === "refused") return false
    if (i + 1 >= tries)
      return yield* new NotHuntaway({ message: `Something on ${base} doesn't answer as a Huntaway server. Is another program using port ${port}?` })
    yield* Effect.sleep("1 second")
  }
})
