import { assert, describe } from "@effect/vitest"
import { Deferred, Effect, Fiber, FileSystem, Stream } from "effect"
import type { BoardMessage } from "@huntaway/contracts"
import { httpClient, itLive, startServer, withSocket } from "./helpers.ts"

const kind = (m: BoardMessage) => (m.type === "project" ? `project:${m.project.name}` : m.type)

const watch = (port: number, token: string, n: number) =>
  Effect.gen(function* () {
    const snapshot = yield* Deferred.make<void>()
    const fiber = yield* withSocket(port, token, (c) =>
      c["board.watch"]({}).pipe(
        Stream.tap((m) => (m.type === "snapshot" ? Deferred.succeed(snapshot, undefined) : Effect.void)),
        Stream.take(n),
        Stream.runCollect,
      ),
    ).pipe(Effect.forkScoped)
    return { fiber, snapshot: Deferred.await(snapshot) }
  })

describe("board.watch over websockets", () => {
  itLive(
    "two sessions see a snapshot, then a project made by a third, live",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { port, token } = yield* startServer()
      const repo = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-e2e-repo-" })
      const http = yield* httpClient(port, token)
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const [first, second] = [yield* watch(port, token, 3), yield* watch(port, token, 3)]
      yield* first.snapshot
      yield* second.snapshot
      yield* http["projects.create"]({ project: { profile_id: profile.id, repo_path: repo, name: "Web" } })
      assert.deepStrictEqual((yield* Fiber.join(first.fiber)).map(kind), ["hello", "snapshot", "project:Web"])
      assert.deepStrictEqual((yield* Fiber.join(second.fiber)).map(kind), ["hello", "snapshot", "project:Web"])
    }),
  )
})
