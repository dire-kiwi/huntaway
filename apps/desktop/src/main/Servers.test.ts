import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { createServer } from "node:http"
import type { Server } from "node:http"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { NodeServices } from "@effect/platform-node"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Layer, Ref, Schema, Stream, SubscriptionRef } from "effect"
import { Digest } from "effect/crypto"
import { FetchHttpClient } from "effect/http"
import { afterEach } from "vite-plus/test"
import { alive } from "../boot/shells.ts"
import { Desktop } from "./Desktop.ts"
import type { DesktopShape } from "./Desktop.ts"
import { Servers } from "./Servers.ts"

const Json = Schema.fromJsonString(Schema.Unknown)
const dirs: Array<string> = []
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true })
})
const temp = () => {
  const d = mkdtempSync(join(tmpdir(), "desktop-servers-"))
  dirs.push(d)
  return d
}

const freePort = () =>
  Effect.callback<number>((resume) => {
    const s = createServer()
    s.listen(0, "127.0.0.1", () => {
      const a = s.address()
      s.close(() => resume(Effect.succeed(typeof a === "object" && a !== null ? a.port : 0)))
    })
  })

type Behaviour = "ready" | "exit" | "backup" | "progress"

const launcher = (file: string, behaviour: Behaviour, token = "tok") => {
  mkdirSync(dirname(file), { recursive: true })
  const says = {
    ready: `echo 'HUNTAWAY_READY {"port":1,"token":"${token}"}'\nexec sleep 600`,
    exit: "echo 'it went wrong' >&2\nexit 1",
    backup: `echo 'HUNTAWAY_BACKUP_FAILED {"reason":"space","why":"No space left on device","dir":"/backups"}'\nexit 1`,
    progress: [
      `head -c 3000 /dev/zero > "$0.backup.db"`,
      `echo 'HUNTAWAY_PROGRESS {"step":"backup","done":0,"total":3000,"file":"'"$0.backup.db"'"}'`,
      `echo 'INFO server: backing up' >&2`,
      "sleep 1",
      `echo 'HUNTAWAY_PROGRESS {"step":"migrate","done":0,"total":2}'`,
      `echo 'HUNTAWAY_PROGRESS {"step":"migrate","done":1,"total":2}'`,
      `echo 'a line of its own on stdout'`,
      `echo 'HUNTAWAY_PROGRESS {"step":"start"}'`,
      `echo 'HUNTAWAY_READY {"port":1,"token":"${token}"}'`,
      "exec sleep 600",
    ].join("\n"),
  }[behaviour]
  writeFileSync(file, `#!/bin/sh\necho "$*" > "$0.args"\nenv > "$0.env"\necho $$ > "$0.pid"\necho x >> "$0.starts"\n${says}\n`)
  chmodSync(file, 0o755)
  return file
}

const serversLayer = (desktop: Partial<DesktopShape> & { readonly dataDir: string; readonly port: number }) =>
  Servers.layer.pipe(
    Layer.provideMerge(Desktop.layerTest(desktop)),
    Layer.provideMerge(Layer.mergeAll(FetchHttpClient.layer, Digest.layerWebCrypto)),
    Layer.provideMerge(NodeServices.layer),
  )

const resolve = Effect.flatMap(Servers, (s) => s.resolve)

const healthServer = (port: number) =>
  Effect.acquireRelease(
    Effect.callback<Server>((resume) => {
      const s = createServer((req, res) => res.writeHead(req.url === "/api/health" ? 200 : 404, { "content-type": "application/json" }).end("{}"))
      s.listen(port, "127.0.0.1", () => resume(Effect.succeed(s)))
    }),
    (s) => Effect.callback<void>((resume) => void s.close(() => resume(Effect.void))),
  )

const setup = (behaviour: Behaviour = "ready", token = "tok") =>
  Effect.map(freePort(), (port) => {
    const dir = temp()
    return { dir, dataDir: join(dir, "data"), port, bin: launcher(join(dir, "bin", "huntaway"), behaviour, token) }
  })

describe("Servers", () => {
  it.live("starts the launcher on the port with the data folder, reads its token, and stops it with the app", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup("ready", "the-token")
      const target = yield* resolve.pipe(Effect.provide(serversLayer({ dataDir, port, serverBin: bin })))
      assert.deepStrictEqual(target, { base: `http://127.0.0.1:${port}`, token: "the-token" })
      assert.strictEqual(readFileSync(`${bin}.args`, "utf8").trim(), `serve --port ${port} --data-dir ${dataDir}`)
      assert.isFalse(alive(Number(readFileSync(`${bin}.pid`, "utf8"))))
      assert.notInclude(readFileSync(`${bin}.env`, "utf8"), "HUNTAWAY_DESKTOP_VERSION")
    }),
  )

  it.live("windows that load together share one start", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup()
      const targets = yield* Effect.all([resolve, resolve, resolve], { concurrency: "unbounded" }).pipe(
        Effect.provide(serversLayer({ dataDir, port, serverBin: bin })),
      )
      assert.strictEqual(new Set(targets.map((t) => t.token)).size, 1)
      assert.strictEqual(readFileSync(`${bin}.starts`, "utf8"), "x\n")
    }),
  )

  it.live("a start begun before any window (prestart) is the one the first window takes, and says this app is starting a server", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup("ready", "early-token")
      yield* Effect.gen(function* () {
        const servers = yield* Servers
        const seen = yield* Ref.make<ReadonlyArray<boolean>>([])
        const [listening, started] = [yield* Deferred.make<void>(), yield* Deferred.make<void>()]
        yield* SubscriptionRef.changes(servers.starting).pipe(
          Stream.runForEach((now) =>
            Deferred.succeed(listening, undefined).pipe(
              Effect.andThen(Ref.updateAndGet(seen, (v) => [...v, now])),
              Effect.flatMap((all) => (!now && all.includes(true) ? Deferred.succeed(started, undefined) : Effect.void)),
            ),
          ),
          Effect.forkScoped,
        )
        yield* Deferred.await(listening)
        yield* servers.prestart
        yield* Deferred.await(started)
        assert.strictEqual((yield* servers.resolve).token, "early-token")
        assert.strictEqual(readFileSync(`${bin}.starts`, "utf8"), "x\n")
        assert.deepStrictEqual(yield* Ref.get(seen), [false, true, false])
      }).pipe(Effect.scoped, Effect.provide(serversLayer({ dataDir, port, serverBin: bin })))
    }),
  )

  it.live("a packaged app starts the server with its login shell's PATH in front of its own", () =>
    Effect.gen(function* () {
      const { dir, dataDir, port, bin } = yield* setup()
      const loginShell = join(dir, "login-shell")
      writeFileSync(loginShell, `#!/bin/sh\nPATH=${join(dir, "login-bin")}:/usr/bin:/bin\nexport PATH\nexec /bin/sh -c "$2"\n`)
      chmodSync(loginShell, 0o755)
      yield* resolve.pipe(Effect.provide(serversLayer({ dataDir, port, serverBin: bin, isPackaged: true, loginShell, path: "/usr/bin:/bin" })))
      assert.include(readFileSync(`${bin}.env`, "utf8").split("\n"), `PATH=${join(dir, "login-bin")}:/usr/bin:/bin`)
    }),
  )

  it.live("uses a server already answering on the port, with the data folder's token, and starts nothing", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup()
      yield* healthServer(port)
      mkdirSync(dataDir)
      writeFileSync(join(dataDir, "auth_token"), "from-the-file\n")
      assert.deepStrictEqual(yield* resolve.pipe(Effect.provide(serversLayer({ dataDir, port, serverBin: bin }))), {
        base: `http://127.0.0.1:${port}`,
        token: "from-the-file",
      })
      assert.isFalse(existsSync(`${bin}.starts`))
    }).pipe(Effect.scoped),
  )

  it.live("remote mode uses the configured server and starts nothing", () =>
    Effect.gen(function* () {
      const { dataDir, bin } = yield* setup()
      const file = { port: null, dataDir: null, host: null, serverBin: null, serverUrl: "https://board.example.invalid/", token: "remote", skipDbBackup: false }
      assert.deepStrictEqual(yield* resolve.pipe(Effect.provide(serversLayer({ dataDir, port: 1, serverBin: bin, file }))), {
        base: "https://board.example.invalid",
        token: "remote",
      })
      assert.isFalse(existsSync(`${bin}.starts`))
    }),
  )

  it.live("a release build passes over an installed version that exits before it's ready, and marks it bad once another is up", () =>
    Effect.gen(function* () {
      const [dir, port] = [temp(), yield* freePort()]
      const [data, resources] = [join(dir, "data"), join(dir, "resources")]
      const appDir = join(data, "app")
      const install = (v: string, b: Behaviour) => {
        launcher(join(appDir, v, "huntaway"), b, `tok-${v}`)
        for (const f of ["ia-shim", "ui/index.html"]) {
          mkdirSync(dirname(join(appDir, v, f)), { recursive: true })
          writeFileSync(join(appDir, v, f), "")
        }
      }
      install("0.3.0", "exit")
      install("0.2.0", "ready")
      launcher(join(resources, "huntaway"), "ready", "tok-bundled")
      writeFileSync(join(appDir, "state.json"), '{"current": "0.3.0", "previous": "0.2.0", "bad": [], "extra": 42}')
      const { target, installed } = yield* Effect.gen(function* () {
        const s = yield* Servers
        return { target: yield* s.resolve, installed: yield* s.installKind }
      }).pipe(Effect.provide(serversLayer({ dataDir: data, port, resourcesDir: resources, appVersion: "0.1.0" })))
      assert.strictEqual(target.token, "tok-0.2.0")
      assert.strictEqual(installed, "other")
      assert.deepStrictEqual(yield* Schema.decodeEffect(Json)(readFileSync(join(appDir, "state.json"), "utf8")), {
        current: "0.3.0",
        previous: "0.2.0",
        bad: ["0.3.0"],
        extra: 42,
      })
      assert.isFalse(existsSync(join(resources, "huntaway.starts")))
      const env = readFileSync(join(appDir, "0.2.0", "huntaway.env"), "utf8")
      for (const expected of [
        "HUNTAWAY_RELEASE_UPDATES=dire-kiwi/huntaway",
        "HUNTAWAY_DESKTOP_VERSION=0.1.0",
        "HUNTAWAY_DESKTOP_INSTALL=other",
        `HUNTAWAY_BUNDLED_SERVER=${join(resources, "huntaway")}`,
      ])
        assert.include(env, expected)
    }),
  )

  it.live("a server that couldn't back up the database says why, and no version is blamed", () =>
    Effect.gen(function* () {
      const [dir, port] = [temp(), yield* freePort()]
      const [data, resources] = [join(dir, "data"), join(dir, "resources")]
      launcher(join(resources, "huntaway"), "backup")
      const error = yield* resolve.pipe(Effect.provide(serversLayer({ dataDir: data, port, resourcesDir: resources })), Effect.flip)
      assert.strictEqual(error.backup?.reason, "space")
      assert.strictEqual(error.message, "It couldn't back up the database: No space left on device")
      assert.isFalse(existsSync(join(data, "app", "state.json")))
    }),
  )

  it.live("a server that exits at once fails the start with its exit, and its last output is kept for the error page", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup("exit")
      const { error, log } = yield* Effect.gen(function* () {
        const s = yield* Servers
        return { error: yield* Effect.flip(s.resolve), log: yield* s.log }
      }).pipe(Effect.provide(serversLayer({ dataDir, port, serverBin: bin })))
      assert.strictEqual(error.message, "Server exited with code 1")
      assert.deepStrictEqual(log, ["it went wrong"])
    }),
  )

  it.live("follows the server's start for the progress page: its steps, the backup's file, and its output but for its lines for the app", () =>
    Effect.gen(function* () {
      const { dataDir, port, bin } = yield* setup("progress", "secret-token")
      yield* Effect.gen(function* () {
        const servers = yield* Servers
        const seen = yield* Ref.make<ReadonlyArray<string>>([])
        const [listening, opened] = [yield* Deferred.make<void>(), yield* Deferred.make<void>()]
        yield* SubscriptionRef.changes(servers.startup).pipe(
          Stream.runForEach((s) =>
            Effect.gen(function* () {
              yield* Deferred.succeed(listening, undefined)
              const view = `${s.step}${s.detail === null ? "" : ` (${s.detail})`}${s.share === null ? "" : ` ${Math.round(s.share * 100)}%`}`
              yield* Ref.update(seen, (all) => (all.at(-1) === view ? all : [...all, view]))
              if (s.step === "Opening the board") yield* Deferred.succeed(opened, undefined)
            }),
          ),
          Effect.forkScoped,
        )
        yield* Deferred.await(listening)
        assert.strictEqual((yield* servers.resolve).token, "secret-token")
        yield* Deferred.await(opened)
        const steps = yield* Ref.get(seen)
        for (const s of [
          "Backing up the database (3 KB of 3 KB, so that it can go back if the new version is no good) 100%",
          "Updating the database (1 of 2) 0%",
          "Updating the database (2 of 2) 50%",
          "Starting the board",
        ])
          assert.include(steps, s)
        assert.strictEqual(steps.at(-1), "Opening the board")
        assert.deepStrictEqual(yield* servers.log, ["INFO server: backing up", "a line of its own on stdout"])
      }).pipe(Effect.scoped, Effect.provide(serversLayer({ dataDir, port, serverBin: bin })))
    }),
  )
})
