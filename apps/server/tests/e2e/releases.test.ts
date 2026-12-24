import { assert, describe } from "@effect/vitest"
import { Deferred, Effect, Fiber, FileSystem, Option, Path, Schema, Stream } from "effect"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { createServer } from "node:http"
import { tmpdir } from "node:os"
import { e2eDataDir, itLive, launcherUrl, launchServer, ownLauncherUrl, rpc, withSocket } from "./helpers.ts"

const entry = new URL("../../src/entry.ts", import.meta.url)
const PLATFORM = `${process.platform === "darwin" ? "mac" : process.platform}-${process.arch}`
type Kind = "good" | "never_up" | "wrong_version" | "dies_after_recovery"
type Ready = { readonly port: number; readonly token: string }

const commitOf = (v: string) => v.replaceAll(".", "").padEnd(40, "c")

const tarball = (version: string, kind: Kind): Buffer => {
  const dir = mkdtempSync(`${tmpdir()}/huntaway-release-`)
  try {
    const top = `huntaway-server-${version}-${PLATFORM}`
    const root = `${dir}/${top}`
    mkdirSync(`${root}/server/src`, { recursive: true })
    mkdirSync(`${root}/ui`)
    copyFileSync(ownLauncherUrl, `${root}/huntaway`)
    chmodSync(`${root}/huntaway`, 0o755)
    writeFileSync(`${root}/ia-shim`, "not run: the test servers run no agents\n")
    writeFileSync(`${root}/ui/index.html`, `<html>release ${version}</html>\n`)
    writeFileSync(`${root}/build.json`, `{ "version": "${version}", "commit": "${commitOf(version)}" }\n`)
    writeFileSync(
      `${root}/server/src/entry.ts`,
      kind === "good"
        ? `import "${entry.href}"\n`
        : kind === "dies_after_recovery"
          ? `if (process.argv[2] !== "--version") process.argv = process.argv.map((a) => (a === "127.0.0.1" ? "192.0.2.1" : a))\nawait import("${entry.href}")\n`
          : kind === "never_up"
            ? `if (process.argv[2] === "--version") console.log("huntaway ${version}")\nelse { console.error("this release never comes up"); process.exit(1) }\n`
            : `console.log("huntaway 0.0.1")\n`,
    )
    execFileSync("tar", ["-czf", `${dir}/out.tar.gz`, top], { cwd: dir })
    return readFileSync(`${dir}/out.tar.gz`)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

const releaseJson = (url: string, version: string, name: string, bytes: Buffer) =>
  `{"tag_name":"v${version}","draft":false,"prerelease":false,"published_at":"2026-11-12T00:00:00Z","body":"notes for ${version}",` +
  `"html_url":"https://github.com/o/r/releases/tag/v${version}","assets":[{"name":"${name}","browser_download_url":"${url}/download/${name}",` +
  `"size":${bytes.length},"digest":"sha256:${createHash("sha256").update(bytes).digest("hex")}"}]}`

const fakeGithub = Effect.acquireRelease(
  Effect.callback<{ readonly url: string; readonly publish: (version: string, kind: Kind) => void; readonly close: () => void }>((resume) => {
    const releases: Array<string> = []
    const files = new Map<string, Buffer>()
    const server = createServer((req, res) => {
      const path = new URL(req.url ?? "/", "http://x").pathname
      if (path === "/repos/o/r/releases") {
        res.writeHead(200, { "content-type": "application/json", etag: `"${releases.length}"` }).end(`[${releases.join(",")}]`)
        return
      }
      const file = files.get(decodeURIComponent(path.replace(/^\/download\//, "")))
      if (file === undefined) res.writeHead(404).end()
      else res.writeHead(200, { "content-length": String(file.length) }).end(file)
    })
    server.listen(0, "127.0.0.1", () => {
      const address = server.address()
      const url = `http://127.0.0.1:${typeof address === "object" && address !== null ? address.port : 0}`
      resume(
        Effect.succeed({
          url,
          publish: (version, kind) => {
            const [bytes, name] = [tarball(version, kind), `huntaway-server-${version}-${PLATFORM}.tar.gz`]
            files.set(name, bytes)
            releases.unshift(releaseJson(url, version, name, bytes))
          },
          close: () => {
            server.closeAllConnections()
            server.close()
          },
        }),
      )
    })
  }),
  (github) => Effect.sync(github.close),
)

const launch = (dataDir: string, api: string) =>
  launchServer(["serve", "--port", "0", "--host", "127.0.0.1", "--data-dir", dataDir, "--no-agents", "--release-updates", "o/r"], {
    HUNTAWAY_RELEASE_API: api,
    HUNTAWAY_BUNDLED_SERVER: undefined,
    HUNTAWAY_DESKTOP_VERSION: undefined,
  })

const statusOf = (r: Ready) => rpc(r.port, r.token, (c) => c["admin.status"]())
const updateTo = (r: Ready, version: string) => rpc(r.port, r.token, (c) => c["admin.updateRelease"]({ version }))

const checkAndWait = (r: Ready) =>
  withSocket(r.port, r.token, (socket) =>
    Effect.gen(function* () {
      const subscribed = yield* Deferred.make<void>()
      const finished = yield* socket["board.watch"]({}).pipe(
        Stream.tap(() => Deferred.succeed(subscribed, undefined)),
        Stream.filter((m) => m.type === "release_download" && (m.download === null || m.download.phase === "failed")),
        Stream.take(1),
        Stream.runHead,
        Effect.forkChild({ startImmediately: true }),
      )
      yield* Deferred.await(subscribed)
      yield* rpc(r.port, r.token, (c) => c["admin.checkRelease"]())
      const event = Option.getOrThrow(yield* Fiber.join(finished))
      return event.type === "release_download" ? event.download : null
    }),
  )

const AppState = Schema.fromJsonString(
  Schema.Struct({
    current: Schema.NullOr(Schema.String),
    previous: Schema.NullOr(Schema.String),
    staged: Schema.NullOr(Schema.String),
    trying: Schema.NullOr(Schema.String),
    bad: Schema.Array(Schema.String),
  }),
)

const installed = (dataDir: string) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) => Effect.flatMap(fs.readFileString(`${dataDir}/app/state.json`), Schema.decodeEffect(AppState)))

describe("release updates, through the launcher", () => {
  itLive(
    "a server updates itself from a staged release, refuses and rolls back from broken ones, and rolls back to what it was installed as",
    Effect.gen(function* () {
      const [fs, path] = [yield* FileSystem.FileSystem, yield* Path.Path]
      const [github, dataDir, installedAs] = [yield* fakeGithub, yield* e2eDataDir, yield* path.fromFileUrl(launcherUrl)]
      github.publish("0.2.0", "good")

      const server = yield* launch(dataDir, github.url)
      const first = yield* server.nextReady
      assert.isNull(yield* checkAndWait(first))
      const before = yield* statusOf(first)
      assert.deepStrictEqual(
        [before.version, before.release?.latest?.version, before.release?.staged, before.release?.rollback_to],
        ["0.1.0", "0.2.0", "0.2.0", null],
      )
      assert.deepStrictEqual((yield* fs.readDirectory(`${dataDir}/app`)).toSorted(), ["0.2.0", "state.json"])

      yield* updateTo(first, "0.2.0")
      const second = yield* server.nextReady
      const updated = yield* statusOf(second)
      assert.strictEqual(updated.version, "0.2.0")
      assert.notStrictEqual(updated.boot_id, before.boot_id)
      assert.deepStrictEqual(
        [updated.release?.exe, updated.release?.bundled_server, updated.release?.rollback_to],
        [`${dataDir}/app/0.2.0/huntaway`, installedAs, "bundled"],
      )
      const health = yield* rpc(second.port, second.token, (c) => c["public.health"]())
      assert.deepStrictEqual([health.version, health.commit], ["0.2.0", commitOf("0.2.0")])
      assert.deepStrictEqual(yield* installed(dataDir), { current: "0.2.0", previous: null, staged: null, trying: null, bad: [] })

      github.publish("0.3.0", "wrong_version")
      assert.include((yield* checkAndWait(second))?.error ?? "", 'printed "huntaway 0.0.1", not 0.3.0')
      assert.deepStrictEqual((yield* fs.readDirectory(`${dataDir}/app`)).toSorted(), ["0.2.0", "state.json"])

      github.publish("0.4.0", "never_up")
      assert.isNull(yield* checkAndWait(second))
      yield* updateTo(second, "0.4.0")
      assert.notStrictEqual(yield* server.exited, 0)
      assert.strictEqual((yield* installed(dataDir)).trying, "0.4.0")

      const again = yield* launch(dataDir, github.url)
      const third = yield* again.nextReady
      assert.strictEqual((yield* statusOf(third)).version, "0.2.0")
      assert.deepStrictEqual(yield* installed(dataDir), { current: "0.2.0", previous: null, staged: null, trying: null, bad: ["0.4.0"] })
      assert.include(yield* again.log, "release 0.4.0 didn't start last time")
      assert.notStrictEqual((yield* rpc(third.port, third.token, (c) => c["admin.checkRelease"]())).release?.latest?.version, "0.4.0")

      yield* rpc(third.port, third.token, (c) => c["admin.rollback"]())
      assert.strictEqual((yield* statusOf(yield* again.nextReady)).version, "0.1.0")
      const state = yield* installed(dataDir)
      assert.deepStrictEqual([state.current, state.bad.toSorted()], [null, ["0.2.0", "0.4.0"]])
    }),
    180_000,
  )

  itLive(
    "a release that fails after Recovery stays trying, and the next start marks it bad and runs the one before",
    Effect.gen(function* () {
      const [github, dataDir] = [yield* fakeGithub, yield* e2eDataDir]
      github.publish("0.5.0", "dies_after_recovery")
      const server = yield* launch(dataDir, github.url)
      const first = yield* server.nextReady
      assert.isNull(yield* checkAndWait(first))
      yield* updateTo(first, "0.5.0")
      assert.notStrictEqual(yield* server.exited, 0)
      const after = yield* installed(dataDir)
      assert.deepStrictEqual([after.current, after.trying], [null, "0.5.0"])

      const again = yield* launch(dataDir, github.url)
      assert.strictEqual((yield* statusOf(yield* again.nextReady)).version, "0.1.0")
      const state = yield* installed(dataDir)
      assert.deepStrictEqual([state.current, state.trying, state.bad], [null, null, ["0.5.0"]])
    }),
    120_000,
  )
})
