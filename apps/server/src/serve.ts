import { Console, Context, Effect, Layer, Redacted, Schema } from "effect"
import { HttpServer } from "effect/http"
import { flushCompileCache } from "node:module"
import { StartupStep } from "@huntaway/contracts"
import { DataDir } from "./platform/DataDir.ts"
import { Identity } from "./platform/Identity.ts"
import { Listening } from "./platform/Listening.ts"
import { ServerConfig, serveArgs } from "./platform/ServerConfig.ts"
import type { ServeFlags } from "./platform/ServerConfig.ts"
import { StartupProgress } from "./platform/StartupProgress.ts"

const ReadyLine = Schema.fromJsonString(Schema.Struct({ port: Schema.Int, token: Schema.NullOr(Schema.String) }))
const StartupLine = Schema.fromJsonString(StartupStep)

const printProgress = (step: StartupStep) =>
  Schema.encodeEffect(StartupLine)(step).pipe(
    Effect.flatMap((line) => Console.log(`HUNTAWAY_PROGRESS ${line}`)),
    Effect.ignore,
  )

export const serve = (flags: ServeFlags) =>
  Effect.gen(function* () {
    const config = yield* ServerConfig
    yield* Effect.addFinalizer(() => Effect.sleep("2 seconds").pipe(Effect.andThen(Effect.sync(() => process.exit(0))), Effect.forkDetach, Effect.asVoid))
    const [{ serverLayer }, { Releases }, { Supervisor }] = yield* Effect.promise(() =>
      Promise.all([import("./Main.ts"), import("./update/Releases.ts"), import("./update/Supervisor.ts")]),
    )
    const context = yield* Layer.build(serverLayer(config)).pipe(Effect.provideService(StartupProgress, printProgress))
    const server = Context.get(context, HttpServer.HttpServer)
    const identity = Context.get(context, Identity)
    yield* Context.get(context, Releases).settle
    const port = server.address._tag === "UnixPathAddress" ? 0 : server.address.port
    yield* Context.get(context, Listening).bound(port)
    yield* Effect.logInfo(`listening on ${HttpServer.formatAddress(server.address)} (host ${identity.hostId}, data ${Context.get(context, DataDir).root})`)
    const line = yield* Schema.encodeEffect(ReadyLine)({ port, token: identity.tokenGiven ? null : Redacted.value(identity.token) })
    yield* Console.log(`HUNTAWAY_READY ${line}`)
    flushCompileCache()
    yield* Context.get(context, Supervisor).started
    return yield* Effect.never
  }).pipe(Effect.scoped, Effect.provide(ServerConfig.layerFrom(serveArgs(flags))))
