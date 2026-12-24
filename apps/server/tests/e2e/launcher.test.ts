import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Path } from "effect"
import { createServer } from "node:net"
import { e2eDataDir, isOwn, itLive, launcherUrl, launchServer, rpc } from "./helpers.ts"

const children = (pid: number) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) =>
    fs.readFileString(`/proc/${pid}/task/${pid}/children`).pipe(
      Effect.orElseSucceed(() => ""),
      Effect.map((text) => text.trim().split(/\s+/).filter(Boolean).map(Number)),
    ),
  )

const environ = (pid: number) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) =>
    Effect.map(
      fs.readFileString(`/proc/${pid}/environ`),
      (text) =>
        new Map(
          text
            .split("\0")
            .filter(Boolean)
            .map((kv) => [kv.slice(0, kv.indexOf("=")), kv.slice(kv.indexOf("=") + 1)] as const),
        ),
    ),
  )

const SERVE = (dataDir: string, port = "0") => ["serve", "--port", port, "--host", "127.0.0.1", "--data-dir", dataDir, "--no-agents"]

const crashingNode = (then: string) =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-node-" })
      yield* fs.writeFileString(`${dir}/node`, `#!/bin/sh\necho run >> "${dir}/runs"\n: > "$(dirname "$HUNTAWAY_RESTART_FILE")/started"\n${then}\n`, {
        mode: 0o755,
      })
      const server = yield* launchServer(SERVE(dir), { HUNTAWAY_NODE: `${dir}/node`, HUNTAWAY_CRASH_BACKOFF: "0" })
      const code = yield* server.exited
      const runs = (yield* fs.readFileString(`${dir}/runs`)).split("\n").filter(Boolean).length
      return { code, runs, log: yield* server.log }
    }),
  )

// The script that keeps node going: a server that needs none (rust/server) execs itself.
describe.skipIf(!isOwn)("bin/huntaway's node", () => {
  itLive(
    "a restart keeps the process id, and the start without a backup is only the first server's",
    Effect.gen(function* () {
      const server = yield* launchServer(SERVE(yield* e2eDataDir), { HUNTAWAY_SKIP_DB_BACKUP_ONCE: "1" })
      const first = yield* server.nextReady
      const [node] = yield* children(server.pid)
      assert.isDefined(node)
      assert.strictEqual((yield* environ(node ?? 0)).get("HUNTAWAY_SKIP_DB_BACKUP_ONCE"), "1")
      const before = yield* rpc(first.port, first.token, (c) => c["admin.status"]())
      yield* rpc(first.port, first.token, (c) => c["admin.restart"]({}))
      const second = yield* server.nextReady
      assert.notStrictEqual((yield* rpc(second.port, second.token, (c) => c["admin.status"]())).boot_id, before.boot_id)
      const [again] = yield* children(server.pid)
      assert.isDefined(again)
      assert.notStrictEqual(again, node)
      assert.isUndefined((yield* environ(again ?? 0)).get("HUNTAWAY_SKIP_DB_BACKUP_ONCE"))
      assert.match(yield* server.log, /re-executing .*bin\/huntaway/)
    }),
  )

  itLive(
    "gives up after five crashes in a row",
    Effect.gen(function* () {
      const r = yield* crashingNode("exit 3")
      assert.strictEqual(r.runs, 6, r.log)
      assert.strictEqual(r.code, 3, "the server's own code")
      assert.match(r.log, /the server stopped with 3; starting it again in 0s \(5 of 5\)/)
      assert.match(r.log, /after starting it again 5 times in a row; giving up/)
    }),
  )

  itLive(
    "starts a server that aborted again, but not one killed, stopped or done",
    Effect.gen(function* () {
      assert.strictEqual((yield* crashingNode("exit 134")).runs, 6)
      for (const signal of ["KILL", "TERM"]) {
        const r = yield* crashingNode(`kill -${signal} $$`)
        assert.strictEqual(r.runs, 1, `${signal}: ${r.log}`)
        assert.notMatch(r.log, /starting it again/)
      }
      assert.strictEqual((yield* crashingNode("exit 0")).runs, 1)
    }),
  )
})

describe("bin/huntaway", () => {
  itLive(
    "a server that fails to start isn't started again",
    Effect.gen(function* () {
      const taken = yield* Effect.acquireRelease(
        Effect.callback<ReturnType<typeof createServer>>((resume) => {
          const s = createServer()
          s.listen(0, "127.0.0.1", () => resume(Effect.succeed(s)))
        }),
        (s) => Effect.sync(() => s.close()),
      )
      const address = taken.address()
      const port = typeof address === "object" && address !== null ? address.port : 0
      const server = yield* launchServer(SERVE(yield* e2eDataDir, String(port)), { HUNTAWAY_CRASH_BACKOFF: "0" })
      assert.strictEqual(yield* server.exited, 1)
      assert.notMatch(yield* server.log, /starting it again/)
    }),
  )

  itLive(
    "a release this host updated to is exec'd at startup, as the same process",
    Effect.gen(function* () {
      const [fs, path, dataDir] = [yield* FileSystem.FileSystem, yield* Path.Path, yield* e2eDataDir]
      const [out, dir] = [`${dataDir}/started`, `${dataDir}/app/9.9.9`]
      yield* fs.makeDirectory(`${dir}/ui`, { recursive: true })
      yield* fs.writeFileString(`${dir}/huntaway`, `#!/bin/sh\necho "$$ $HUNTAWAY_BUNDLED_SERVER $*" > ${out}\n`, { mode: 0o755 })
      yield* fs.writeFileString(`${dir}/ia-shim`, "")
      yield* fs.writeFileString(`${dir}/ui/index.html`, "")
      yield* fs.writeFileString(`${dataDir}/app/state.json`, '{"current":"9.9.9","bad":[]}')
      const args = [...SERVE(dataDir), "--release-updates", "o/r"]
      const server = yield* launchServer(args, { HUNTAWAY_DESKTOP_VERSION: undefined, HUNTAWAY_BUNDLED_SERVER: undefined })
      assert.strictEqual(yield* server.exited, 0)
      const [pid, bundled, ...given] = (yield* fs.readFileString(out)).trim().split(" ")
      assert.strictEqual(Number(pid), server.pid, "the release runs as the launcher's process")
      assert.strictEqual(bundled, yield* fs.realPath(yield* path.fromFileUrl(launcherUrl)), "so that Roll back can come back to this server")
      assert.deepStrictEqual(given, args)
      assert.include(yield* fs.readFileString(`${dataDir}/app/state.json`), '"trying":"9.9.9"')
    }),
  )
})
