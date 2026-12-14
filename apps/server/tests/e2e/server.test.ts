import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Path } from "effect"
import { itLive, rpc, startServer } from "./helpers.ts"

const processesMentioning = Effect.fn(function* (text: string) {
  const fs = yield* FileSystem.FileSystem
  const pids = (yield* fs.readDirectory("/proc")).filter((name) => /^\d+$/.test(name))
  const found = yield* Effect.forEach(
    pids,
    (pid) =>
      fs.readFileString(`/proc/${pid}/cmdline`).pipe(
        Effect.map((cmdline) => (cmdline.includes(text) ? [pid] : [])),
        Effect.orElseSucceed(() => []),
      ),
    { concurrency: 16 },
  )
  return found.flat()
})

describe("the server, through its launcher", () => {
  itLive(
    "starts on a free port, answers the typed client and stops on SIGTERM",
    Effect.gen(function* () {
      const [fs, path] = [yield* FileSystem.FileSystem, yield* Path.Path]
      const { port, token, dataDir, process: server } = yield* startServer()
      assert.isAbove(port, 0)
      assert.notStrictEqual(token, "")

      const { health, info } = yield* rpc(port, token, (c) => Effect.all({ health: c["public.health"](), info: c["host.info"]() }, { concurrency: 1 }))
      assert.isTrue(health.ok)
      assert.strictEqual(info.host_id, health.host_id)
      assert.strictEqual((yield* fs.readFileString(path.join(dataDir, "host_id"))).trim(), health.host_id)

      yield* server
        .kill({ killSignal: "SIGTERM" })
        .pipe(
          Effect.andThen(server.exitCode),
          Effect.timeoutOrElse({ duration: "3 seconds", orElse: () => Effect.die("the server was still running 3 seconds after SIGTERM") }),
        )
      assert.deepStrictEqual(yield* processesMentioning(dataDir), [])
    }),
  )
})
