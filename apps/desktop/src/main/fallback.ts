import { Effect, Ref, Schema } from "effect"

export const BackupFailure = Schema.Struct({ reason: Schema.String, why: Schema.String, dir: Schema.String })
export type BackupFailure = typeof BackupFailure.Type

export class StartFailed extends Schema.TaggedError<StartFailed, { readonly brand: unique symbol }>()("StartFailed", {
  message: Schema.String,
  early: Schema.Boolean,
  backup: Schema.NullOr(BackupFailure),
}) {}

export class NoServer extends Schema.TaggedError<NoServer, { readonly brand: unique symbol }>()("NoServer", { message: Schema.String }) {}

export interface Choice {
  readonly version: string | null
}

export interface FallbackOptions<C extends Choice, R> {
  readonly choose: (skip: ReadonlyArray<string>) => Effect.Effect<C, NoServer, R>
  readonly start: (choice: C, lateReady: Effect.Effect<void, never, R>) => Effect.Effect<string | null, StartFailed, R>
  readonly portTaken: Effect.Effect<boolean, never, R>
  readonly failed: Ref.Ref<ReadonlyArray<string>>
  readonly saveBad: (version: string) => Effect.Effect<void, never, R>
  readonly stopping: Effect.Effect<boolean>
}

export const startWithFallback = Effect.fn("startWithFallback")(function* <C extends Choice, R>(options: FallbackOptions<C, R>) {
  const forget = Ref.set(options.failed, [])
  const save = Effect.flatMap(Ref.getAndSet(options.failed, []), (versions) => Effect.forEach(versions, options.saveBad, { concurrency: 1, discard: true }))
  const saveUnlessStopping = Effect.flatMap(options.stopping, (stop) => (stop ? Effect.void : save))
  for (;;) {
    const choice = yield* options.choose(yield* Ref.get(options.failed)).pipe(Effect.tapError(() => forget))
    const result = yield* Effect.result(options.start(choice, saveUnlessStopping))
    if (result._tag === "Success") {
      yield* save
      return { token: result.success, choice }
    }
    const error = result.failure
    if (!error.early) return yield* error
    if (choice.version === null || error.backup !== null || (yield* options.stopping) || (yield* options.portTaken)) {
      yield* forget
      return yield* error
    }
    const version = choice.version
    yield* Ref.update(options.failed, (failed) => (failed.includes(version) ? failed : [...failed, version]))
  }
})
