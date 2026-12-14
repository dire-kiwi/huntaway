import { spawnSync } from "node:child_process"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Stream } from "effect"
import { Pty } from "./Pty.ts"

const hasPython = spawnSync("python3", ["-V"]).status === 0

describe("Pty", () => {
  it.live.skipIf(!hasPython)("a resize as soon as it's spawned is the size its command gets", () =>
    Effect.gen(function* () {
      const term = yield* (yield* Pty).spawn("sh", ["-c", 'while [ "$(stty size)" = "24 80" ]; do sleep 0.05; done; echo "size: $(stty size)"'], {
        env: {},
        cols: 80,
        rows: 24,
      })
      yield* term.resize(150, 40)
      const out = yield* term.output.pipe(
        Stream.decodeText(),
        Stream.runFold(
          () => "",
          (all, chunk) => all + chunk,
        ),
        Effect.timeout("10 seconds"),
      )
      assert.include(out, "size: 40 150")
    }).pipe(Effect.scoped, Effect.provide(Pty.layer.pipe(Layer.provide(NodeServices.layer)))),
  )
})
