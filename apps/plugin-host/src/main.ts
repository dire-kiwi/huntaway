import * as NodeRuntime from "@effect/platform-node/NodeRuntime"
import * as NodeServices from "@effect/platform-node/NodeServices"
import * as NodeSink from "@effect/platform-node/NodeSink"
import * as NodeStream from "@effect/platform-node/NodeStream"
import { Effect, Layer, Logger } from "effect"
import { FetchHttpClient } from "effect/http"
import type { Plugin } from "@huntaway/plugin"
import { installedFor } from "./installed.ts"
import { makeHandle } from "./Plugins.ts"
import { Board } from "./wire.ts"

// HE-141, R7.13: the plugin host, the Node program the Rust server starts so its TypeScript plugins run as they do on
// the TS server (docs/plan/rust/01-crates.md, Plugins; docs/plan/15-plugins.md). The server talks to it over its stdin
// and stdout (wire.ts); its log goes to stderr, which the server logs. It ends when its stdin does: the server is gone.
//
//   node apps/plugin-host/src/main.ts [--demo] [--plugins <module>#<export>]
//
// `--demo` adds the example `notes` plugin, as a demo board has it. `--plugins` runs the list a module exports instead
// of the installed ones (the Rust server's tests: apps/plugin-host/tests/plugins.ts).

const isPlugin = (u: unknown): u is Plugin => typeof u === "object" && u !== null && "id" in u && typeof u.id === "string" && "make" in u

/** The plugins `<module>#<export>` lists. */
const fromModule = (spec: string) =>
  Effect.gen(function* () {
    const hash = spec.lastIndexOf("#")
    const file = hash < 0 ? spec : spec.slice(0, hash)
    const name = hash < 0 ? "default" : spec.slice(hash + 1)
    const module: Readonly<Record<string, unknown>> = yield* Effect.promise(() => import(new URL(file, `file://${process.cwd()}/`).href))
    const list = module[name]
    return Array.isArray(list) ? list.filter(isPlugin) : []
  })

const program = Effect.gen(function* () {
  const args = process.argv.slice(2)
  const at = args.indexOf("--plugins")
  const given = at < 0 ? undefined : args[at + 1]
  const plugins = given === undefined ? installedFor(args.includes("--demo")) : yield* fromModule(given)
  const board = yield* Board
  yield* board.serve(yield* makeHandle(plugins))
})

const failure = (cause: unknown) => new Error(String(cause))
const stdin = NodeStream.fromReadable({ evaluate: () => process.stdin, onError: failure, closeOnDone: false })
const stdout = NodeSink.fromWritable<Error, string>({ evaluate: () => process.stdout, onError: failure, endOnDone: false })

program.pipe(
  Effect.scoped,
  Effect.provide(Layer.mergeAll(Board.layer(stdin, stdout), NodeServices.layer, FetchHttpClient.layer)),
  Effect.provideService(Logger.LogToStderr, true),
  NodeRuntime.runMain,
)
