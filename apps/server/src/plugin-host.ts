import * as NodeRuntime from "@effect/platform-node/NodeRuntime"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, Layer, Schema, Stream } from "effect"
import { FetchHttpClient } from "effect/http"
import { writeSync } from "node:fs"
import notes from "@huntaway/plugin/example/notes"
import { LoggingLive } from "./platform/Logging.ts"
import { installed } from "./plugins/installed.ts"
import { sidecar, SidecarConfig } from "./plugins/sidecar.ts"

const writeLine = (line: string) =>
  Effect.sync(() => {
    const bytes = new TextEncoder().encode(`${line}\n`)
    for (let at = 0; at < bytes.length;) at += writeSync(1, bytes, at)
  })

NodeRuntime.runMain(
  Schema.decodeUnknownEffect(Schema.fromJsonString(SidecarConfig))(process.argv[2]).pipe(
    Effect.flatMap((config) => {
      const lines = Stream.fromAsyncIterable(process.stdin, String).pipe(
        Stream.decodeText(),
        Stream.splitLines,
        Stream.filter((l) => l.trim() !== ""),
      )
      return sidecar(config.demo ? [...installed, notes] : installed, config, lines, writeLine)
    }),
    Effect.scoped,
    Effect.andThen(Effect.sync(() => process.exit(0))),
    Effect.provide(Layer.mergeAll(NodeServices.layer, FetchHttpClient.layer, LoggingLive)),
  ),
)
