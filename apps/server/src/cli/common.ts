import { Config, Console, Effect, Layer, Option, Runtime, Schema } from "effect"

export class CliExit extends Schema.TaggedError<CliExit, { readonly brand: unique symbol }>()("CliExit", { code: Schema.Int }) {
  readonly [Runtime.errorReported] = false
  get [Runtime.errorExitCode](): number {
    return this.code
  }
}

export const cliFail = (prefix: string, message: string, code = 1) =>
  Console.error(`${prefix}: ${message}`).pipe(Effect.andThen(Effect.fail(new CliExit({ code }))))

export const resolveDataDir = (given: Option.Option<string>) =>
  Effect.gen(function* () {
    const home = yield* Config.String("HOME").pipe(Config.withDefault("/"))
    const dataHome = yield* Config.String("XDG_DATA_HOME").pipe(Config.withDefault(`${home}/.local/share`))
    const fromEnv = yield* Config.String("HUNTAWAY_DATA_DIR").pipe(Config.option)
    return Option.getOrElse(
      Option.orElse(given, () => fromEnv),
      () => `${dataHome}/huntaway-effect`,
    )
  })

export const usingLayer =
  <ROut, LE, RIn>(layer: Layer.Layer<ROut, LE, RIn>) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    Effect.scoped(Effect.flatMap(Layer.build(layer), (context) => Effect.provideContext(effect, context)))
