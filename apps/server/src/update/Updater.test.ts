import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, FileSystem, Layer, Queue, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { Base64 } from "effect/encoding"
import { HttpClient, HttpClientResponse } from "effect/http"
import type { BoardEvent, UpdateRequest } from "@huntaway/contracts"
import { randomBytes } from "node:crypto"
import type { ChildProcessSpawner } from "effect/process"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import { Events } from "../platform/Events.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { Releases } from "./Releases.ts"
import { Restarts } from "./Restarts.ts"
import { Service } from "./Service.ts"
import { Supervisor } from "./Supervisor.ts"
import { Systemd } from "./Systemd.ts"
import { buildsShim, pnpmCommand, Updater } from "./Updater.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const json = (v: unknown) => Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(v).pipe(Effect.orDie)
const DEPLOYED = "http://127.0.0.1:1/deployed"
const deployment = (commit: () => string | null) =>
  HttpClient.make((req) => Effect.map(json({ ok: true, commit: commit() }), (body) => HttpClientResponse.fromWeb(req, new Response(body, { status: 200 }))))
const commit = (dir: string, message: string) => Effect.andThen(git(dir, ["commit", "-q", "--allow-empty", "-m", message]), git(dir, ["rev-parse", "HEAD"]))

const checkout = Effect.gen(function* () {
  const root = yield* tempDir
  const origin = `${root}/origin`
  yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.makeDirectory(origin))
  yield* git(origin, ["init", "-q", "-b", "master"])
  const first = yield* commit(origin, "first")
  yield* git(root, ["clone", "-q", origin, "src"])
  for (const [k, v] of Object.entries({ "user.name": "t", "user.email": "t@example.com" })) yield* git(`${root}/src`, ["config", k, v])
  return { origin, src: `${root}/src`, first }
})

const host = (src: string, deployed: () => string | null = () => null, config: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const mocks = Layer.mergeAll(
      Layer.succeed(HttpClient.HttpClient, deployment(deployed)),
      Supervisor.layerTest(() => Effect.void),
      Systemd.layerTest({ booted: false }),
    )
    const layer = Layer.fresh(Updater.layer).pipe(
      Layer.provideMerge(Layer.mergeAll(Layer.fresh(Releases.layer), Layer.fresh(Service.layer))),
      Layer.provideMerge(Layer.fresh(Restarts.layer)),
      Layer.provideMerge(mocks),
      Layer.provideMerge(TestBoard({ sourceDir: src, updateFrom: DEPLOYED, path: "", ...config })),
    )
    const context = yield* Layer.build(layer)
    return { updater: Context.get(context, Updater), context }
  })
const bareHost = (config: Partial<ServerConfigShape>) => host("/nonexistent", () => null, { sourceDir: null, ...config })
const reasonOf = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) =>
  Effect.map(Effect.flip(eff), (e) => ("reason" in e && typeof e.reason === "string" ? e.reason : e._tag))
const size = (b: UpdateRequest) => Base64.decode(b.bundle ?? "").pipe((r) => (r._tag === "Success" ? r.success.length : -1))
type LiveEnv = FileSystem.FileSystem | ChildProcessSpawner.ChildProcessSpawner | Scope.Scope
const live = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, LiveEnv>, A, never>) =>
  it.live(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(NodeServices.layer)), 30_000)

describe("following a deployment", () => {
  live("offers_the_commits_a_deployment_runs_ahead_of_this_host", function* () {
    const { origin, src } = yield* checkout
    yield* commit(origin, "second")
    const ahead = yield* commit(origin, "third")
    const { updater } = yield* host(src, () => ahead)
    yield* updater.checkDeployed
    const s = yield* updater.status
    eq([s.deployed?.commit, s.deployed?.error, s.update_from, s.updates_from], [ahead, null, DEPLOYED, "checkout"])
    eq(
      s.deployed_commits?.map((c) => c.slice(c.indexOf(" ") + 1)),
      ["third", "second"],
    )
  })
  live("offers_nothing_for_a_deployment_behind_or_beside_this_host", function* () {
    const { origin, src, first } = yield* checkout
    yield* commit(src, "local")
    const behind = (yield* host(src, () => first)).updater
    yield* behind.checkDeployed
    let s = yield* behind.status
    is(s.deployed?.commit, first)
    eq(s.deployed_commits, [])
    const beside = yield* commit(origin, "elsewhere")
    const { updater } = yield* host(src, () => beside)
    yield* updater.checkDeployed
    s = yield* updater.status
    eq([s.deployed?.commit, s.deployed?.error], [beside, null])
    eq(s.deployed_commits, [])
  })
  live("keeps_the_last_commit_when_a_check_fails", function* () {
    const { origin, src } = yield* checkout
    const ahead = yield* commit(origin, "second")
    let reports: string | null = ahead
    const { updater } = yield* host(src, () => reports)
    yield* updater.checkDeployed
    for (const [c, why] of [
      { c: null, why: "doesn't say which commit" },
      { c: "0".repeat(40), why: "isn't on this checkout's origin" },
    ].map((x) => [x.c, x.why] as const)) {
      reports = c
      yield* updater.checkDeployed
      const d = (yield* updater.status).deployed
      is(d?.commit, ahead)
      has(d?.error ?? "", why)
    }
    is((yield* updater.status).deployed_commits?.length, 1)
  })
})

describe("a hub's Update", () => {
  live("a_hub_bundles_only_the_commits_a_host_lacks", function* () {
    const [fs, { src }] = [yield* FileSystem.FileSystem, yield* checkout]
    yield* fs.writeFile(`${src}/big.bin`, new Uint8Array(randomBytes(3 << 20)))
    yield* git(src, ["add", "big.bin"])
    const hostRuns = yield* commit(src, "big")
    const hostDir = `${yield* tempDir}/host`
    yield* git(src, ["clone", "-q", src, hostDir])
    yield* commit(src, "second")
    const head = yield* commit(src, "third")
    const { updater } = yield* host(src)
    const thin = yield* updater.bodyFor(hostRuns)
    eq([thin.branch, thin.commit, thin.version], ["master", head, "0.1.0"])
    assert.isBelow(size(thin), 64 << 10)
    const file = `${hostDir}/../in.bundle`
    const bytes = Base64.decode(thin.bundle ?? "")
    if (bytes._tag === "Success") yield* fs.writeFile(file, bytes.success)
    yield* git(hostDir, ["fetch", "-q", file, "refs/heads/master:refs/remotes/hub/master"])
    yield* git(hostDir, ["merge", "-q", "--ff-only", head])
    is(yield* git(hostDir, ["rev-parse", "HEAD"]), head)
    const beside = yield* git(src, ["commit-tree", "-m", "beside", `${hostRuns}^{tree}`])
    for (const since of [null, head, "0123456789abcdef0123456789abcdef01234567", beside, "not a commit"]) {
      assert.isAbove(size(yield* updater.bodyFor(since)), 3 << 20, `since ${since}`)
    }
  })
  live("a hub without a checkout sends its commit, and a release hub its version", function* () {
    eq(yield* (yield* bareHost({ commit: "abc" })).updater.bodyFor(null), { commit: "abc", version: "0.1.0" })
    eq(yield* (yield* bareHost({ commit: null, releaseRepo: "o/r" })).updater.bodyFor(null), { version: "0.1.0" })
    is((yield* Effect.flip((yield* bareHost({ commit: null })).updater.bodyFor(null)))._tag, "Unavailable")
  })
  live("a_checkout_host_needs_the_hubs_commit", function* () {
    const bare = yield* bareHost({})
    has(yield* reasonOf(bare.updater.update({ commit: "abc", version: "0.2.0" })), "isn't running from a source checkout")
    const { updater } = yield* host((yield* checkout).src)
    has(yield* reasonOf(updater.update({ version: "0.2.0" })), "runs a release rather than a checkout")
    const rel = yield* bareHost({ releaseRepo: "o/r" })
    eq(yield* rel.updater.update({ commit: "abc", version: "0.1.0" }), { ok: true, up_to_date: true })
    is((yield* Effect.flip(rel.updater.update({ commit: "abc" })))._tag, "Invalid")
  })
  live("a host's checkout refuses what it can't fast-forward to", function* () {
    const [fs, { origin, src, first }] = [yield* FileSystem.FileSystem, yield* checkout]
    const { updater } = yield* host(src)
    eq(yield* updater.update({ commit: first }), { ok: true, up_to_date: true })
    const elsewhere = yield* git(origin, ["commit-tree", "-m", "elsewhere", `${first}^{tree}`])
    has(yield* reasonOf(updater.update({ commit: elsewhere })), "isn't on origin/master")
    has(yield* reasonOf(updater.update({ commit: elsewhere, branch: "main", bundle: "" })), "on master, the hub's on main")
    yield* fs.writeFileString(`${src}/tracked`, "one")
    yield* git(src, ["add", "tracked"])
    yield* commit(src, "tracked")
    yield* fs.writeFileString(`${src}/tracked`, "two")
    has(yield* reasonOf(updater.update({ commit: yield* commit(origin, "ahead") })), "uncommitted changes")
  })
  live("a host fast-forwards to a hub's commit, and a failed build keeps the old server", function* () {
    const { origin, src } = yield* checkout
    const ahead = yield* commit(origin, "ahead")
    const { updater, context } = yield* host(src)
    const queue = yield* Queue.unbounded<BoardEvent>()
    yield* (yield* Context.get(context, Events).watch(undefined)).live.pipe(
      Stream.runForEach((e) => Queue.offer(queue, e)),
      Effect.forkScoped,
    )
    eq(yield* updater.update({ commit: ahead }), { ok: true, commit: ahead })
    is(yield* git(src, ["rev-parse", "HEAD"]), ahead)
    const phases: Array<string> = []
    for (;;) {
      const e = yield* Queue.take(queue)
      if (e.type !== "restart") continue
      phases.push(e.phase)
      if (e.phase === "failed") {
        has(e.error ?? "", "failed to run npx")
        break
      }
    }
    eq(phases, ["building_ui", "failed"])
    is((yield* Context.get(context, Restarts).current)?.phase, "failed")
  })
})

describe("the rebuild's helpers", () => {
  live("a_rebuild_without_cargo_keeps_a_prebuilt_ia_shim", function* () {
    const fs = yield* FileSystem.FileSystem
    const [server, cargoDir, empty] = [yield* tempDir, yield* tempDir, yield* tempDir]
    yield* fs.writeFileString(`${cargoDir}/cargo`, "")
    assert.isTrue(yield* buildsShim(empty, server))
    yield* fs.makeDirectory(`${server}/bin`)
    yield* fs.writeFileString(`${server}/bin/ia-shim`, "")
    eq([yield* buildsShim(empty, server), yield* buildsShim("", server), yield* buildsShim(`${empty}:${cargoDir}`, server)], [false, false, true])
  })
  live("a_rebuild_runs_pnpm_from_path_else_the_pinned_one_through_npx", function* () {
    const fs = yield* FileSystem.FileSystem
    const [src, bin, empty] = [yield* tempDir, yield* tempDir, yield* tempDir]
    yield* fs.writeFileString(`${src}/package.json`, '{"packageManager":"pnpm@10.34.9+sha512.abc"}')
    eq(yield* pnpmCommand(empty, src), ["npx", ["--yes", "pnpm@10.34.9"]])
    yield* fs.writeFileString(`${bin}/pnpm`, "")
    eq(yield* pnpmCommand(`${empty}:${bin}`, src), ["pnpm", []])
    eq(yield* pnpmCommand(empty, empty), ["npx", ["--yes", "pnpm"]])
  })
})
