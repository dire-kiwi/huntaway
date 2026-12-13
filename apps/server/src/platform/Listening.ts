import { Context, Deferred, Effect, Layer, Ref } from "effect"
import { ServerConfig } from "./ServerConfig.ts"

export class Listening extends Context.Service<Listening>()("huntaway-server/platform/Listening", {
  make: Effect.gen(function* () {
    const port = yield* Ref.make((yield* ServerConfig).port)
    const bound = yield* Deferred.make<void>()
    return {
      port: Ref.get(port),
      bound: (p: number) => Ref.set(port, p).pipe(Effect.andThen(Deferred.succeed(bound, undefined)), Effect.asVoid),
      up: Deferred.await(bound),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
