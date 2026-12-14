import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Context, Deferred, Effect, FileSystem, Layer, Queue, Ref, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { HttpClient, HttpClientResponse } from "effect/http"
import type { BoardEvent, ReleaseStatus } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { Events } from "../platform/Events.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { readInstalled, writeInstalled } from "./releases/appDir.ts"
import { emptyInstalled } from "./releases/installed.ts"
import type { Installed } from "./releases/installed.ts"
import { Releases } from "./Releases.ts"
import { Restarts } from "./Restarts.ts"
import { NOT_SUPERVISED, Supervisor } from "./Supervisor.ts"
import type { ExecCall } from "./Supervisor.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const json = (v: unknown) => Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(v).pipe(Effect.orDie)
const tagOf = <A, E extends { readonly _tag: string }>(e: Effect.Effect<A, E>) => Effect.map(Effect.flip(e), (x) => x._tag)
const whyOf = <A, E extends { readonly _tag: string }>(e: Effect.Effect<A, E>) =>
  Effect.map(Effect.flip(e), (x) => (x._tag === "Invalid" && "reason" in x && typeof x.reason === "string" ? x.reason : x._tag))
type Serve = "whole" | "cut" | Deferred.Deferred<void>
type Fail = readonly [number, Record<string, string>] | null

const fakeOf = (releases: ReadonlyArray<unknown> = []) => ({
  releases,
  etag: '"one"',
  fail: null as Fail,
  manifestFail: null as Fail,
  notModified: 0,
  manifests: 0,
  downloads: 0,
  files: new Map<string, { bytes: Uint8Array; serve: Serve }>(),
})
type Fake = ReturnType<typeof fakeOf>

const github = (fake: Fake) =>
  HttpClient.make((request, url) => {
    const res = (body: ConstructorParameters<typeof Response>[0], init: ConstructorParameters<typeof Response>[1]) =>
      HttpClientResponse.fromWeb(request, new Response(body, init))
    const err = ([status, headers]: readonly [number, Record<string, string>]) =>
      res('{"message":"nope"}', { status, headers: { "content-type": "application/json", ...headers } })
    return Effect.gen(function* () {
      if (url.pathname === "/repos/o/r/releases") {
        if (fake.fail !== null) return err(fake.fail)
        if (request.headers["if-none-match"] === fake.etag) return (fake.notModified++, res(null, { status: 304 }))
        return res(yield* json(fake.releases), { status: 200, headers: { etag: fake.etag } })
      }
      const name = decodeURIComponent(url.pathname.replace(/^\/download\//, ""))
      const file = fake.files.get(name)
      if (file !== undefined) {
        fake.downloads++
        const headers = { "content-length": String(file.bytes.length) }
        if (file.serve === "cut") {
          const half = file.bytes.slice(0, Math.floor(file.bytes.length / 2))
          const body = new ReadableStream<Uint8Array>({ start: (c) => (c.enqueue(half), c.error(new Error("connection reset"))) })
          return res(body, { status: 200, headers })
        }
        if (file.serve !== "whole") yield* Deferred.await(file.serve)
        return res(file.bytes, { status: 200, headers })
      }
      if (name.endsWith("-release.json")) fake.manifests++
      if (fake.manifestFail !== null) return err(fake.manifestFail)
      const v = name.replace(/^huntaway-/, "").replace(/-release\.json$/, "")
      return res(yield* json({ version: v, shell: `shell-${v}`, electron: "38.0.0" }), { status: 200 })
    })
  })

const DIGEST = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
const asset = (name: string, digest: string | null) => ({ name, browser_download_url: `http://gh/download/${name}`, size: 42, digest })
const release = (tag: string, prerelease = false) => {
  const v = tag.replace(/^v+/, "")
  const names = [`huntaway-server-${v}-linux-x64.tar.gz`, `huntaway-${v}-linux-x64.pacman`, `huntaway-${v}-release.json`]
  return {
    tag_name: tag,
    draft: false,
    prerelease,
    published_at: "2026-10-01T00:00:00Z",
    body: `notes for ${v}`,
    html_url: `https://github.com/o/r/releases/tag/${tag}`,
    assets: names.map((n) => asset(n, DIGEST)),
  }
}
const serverFiles = (dir: string, script: string, ui = true) => {
  mkdirSync(`${dir}/ui`, { recursive: true })
  writeFileSync(`${dir}/huntaway`, `#!/bin/sh\n${script}\n`)
  chmodSync(`${dir}/huntaway`, 0o755)
  writeFileSync(`${dir}/ia-shim`, "shim")
  if (ui) writeFileSync(`${dir}/ui/index.html`, "<html>")
  else rmSync(`${dir}/ui`, { recursive: true })
}
const tarball = (
  v: string,
  opts: { readonly script?: string; readonly extra?: ReadonlyArray<string>; readonly link?: boolean; readonly ui?: boolean } = {},
) => {
  const dir = mkdtempSync(`${tmpdir()}/huntaway-tarball-`)
  try {
    const top = `huntaway-server-${v}-linux-x64`
    serverFiles(`${dir}/${top}`, opts.script ?? `echo 'huntaway ${v}'`, opts.ui ?? true)
    if (opts.link === true) symlinkSync("/etc", `${dir}/${top}/etc`)
    writeFileSync(`${dir}/evil`, "outside")
    execFileSync("tar", ["-czPf", "out.tar.gz", top, ...(opts.extra ?? [])], { cwd: dir, stdio: ["ignore", "ignore", "pipe"] })
    return new Uint8Array(readFileSync(`${dir}/out.tar.gz`))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}
const served = (fake: Fake, tag: string, bytes: Uint8Array, serve: Serve = "whole") => {
  const r = release(tag)
  const name = r.assets[0]?.name ?? ""
  fake.files.set(name, { bytes, serve })
  return { ...r, assets: [{ ...asset(name, `sha256:${createHash("sha256").update(bytes).digest("hex")}`), size: bytes.length }, ...r.assets.slice(1)] }
}
const relist = (fake: Fake, releases: ReadonlyArray<unknown>) => {
  fake.releases = releases
  fake.etag = `"${fake.etag.length}-${releases.length}-${Math.floor(fake.downloads)}-${fake.manifests}"`
}

const DESKTOP: Partial<ServerConfigShape> = {
  releaseRepo: "o/r",
  releaseApi: "http://gh",
  platform: "linux-x64",
  desktopVersion: "0.1.0",
  desktopShell: "shell-0.2.0",
  desktopInstall: "pacman",
  bundledServer: "/opt/Huntaway/resources/huntaway",
}
const host = (fake: Fake, config: Partial<ServerConfigShape> = {}, dataDir?: string) =>
  Effect.gen(function* () {
    const dir = dataDir ?? (yield* tempDir)
    const execs = yield* Ref.make<ReadonlyArray<ExecCall & { readonly state: Installed }>>([])
    const onExec = (call: ExecCall) =>
      readInstalled(`${dir}/app`).pipe(
        Effect.flatMap((s) => Ref.update(execs, (all) => [...all, { ...call, state: s }])),
        Effect.provide(NodeServices.layer),
      )
    const layer = Layer.fresh(Releases.layer).pipe(
      Layer.provideMerge(Layer.fresh(Restarts.layer)),
      Layer.provideMerge(Layer.mergeAll(Layer.succeed(HttpClient.HttpClient, github(fake)), Supervisor.layerTest(onExec))),
      Layer.provideMerge(TestBoard({ version: "0.1.0", exe: "/usr/lib/huntaway/huntaway", ...DESKTOP, ...config, dataDir: dir })),
    )
    const context = yield* Layer.build(layer)
    return { context, releases: Context.get(context, Releases), dir, app: `${dir}/app`, execs }
  })
type Host = Effect.Success<ReturnType<typeof host>>

const events = (h: Host) =>
  Effect.gen(function* () {
    const [watch, queue] = [yield* Context.get(h.context, Events).watch(undefined), yield* Queue.unbounded<BoardEvent>()]
    yield* watch.live.pipe(
      Stream.runForEach((e) => Queue.offer(queue, e)),
      Effect.forkScoped,
    )
    return queue
  })
const finished = (queue: Queue.Queue<BoardEvent>, version?: string) =>
  Effect.gen(function* () {
    for (;;) {
      const e = yield* Queue.take(queue)
      if (e.type !== "release_download") continue
      if (e.download === null) return { phase: "staged" as const, error: null }
      if (e.download.phase === "failed" && (version === undefined || e.download.version === version))
        return { phase: "failed" as const, error: e.download.error }
    }
  })
const jobFails = (queue: Queue.Queue<BoardEvent>) =>
  Effect.gen(function* () {
    const phases: Array<string> = []
    for (;;) {
      const e = yield* Queue.take(queue)
      if (e.type !== "restart") continue
      if (phases.at(-1) !== e.phase) phases.push(e.phase)
      if (e.phase === "failed") return { phases, error: e.error ?? "" }
    }
  })
const status = (h: Host) => Effect.map(h.releases.status, (s): ReleaseStatus => s ?? assert.fail("release updates are off"))
const check = (h: Host) => Effect.andThen(h.releases.check, status(h))
const entries = (h: Host) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) =>
    fs.readDirectory(h.app).pipe(
      Effect.orElseSucceed((): ReadonlyArray<string> => []),
      Effect.map((a) => a.toSorted((x, y) => x.localeCompare(y))),
    ),
  )
const state = (h: Host) => readInstalled(h.app)
const write = (h: Host, s: Partial<Installed>) => writeInstalled(h.app, { ...emptyInstalled, ...s })
const setPre = (h: Host, on: boolean) => Context.get(h.context, SettingsRepo).set("release_prereleases", on ? "true" : null)
const checkWait = (h: Host, version?: string) => Effect.flatMap(events(h), (q) => Effect.andThen(h.releases.check, finished(q, version)))
const runJob = <A, E>(h: Host, trigger: Effect.Effect<A, E>) => Effect.flatMap(events(h), (q) => Effect.andThen(trigger, jobFails(q)))
const servedHost = (tag = "v0.2.0", serve: Serve = "whole") =>
  Effect.gen(function* () {
    const fake = fakeOf()
    fake.releases = [served(fake, tag, tarball(tag.replace(/^v/, "")), serve)]
    return { fake, h: yield* host(fake) }
  })
const blockBackups = (h: Host) => (rmSync(`${h.dir}/backups`, { recursive: true, force: true }), writeFileSync(`${h.dir}/backups`, ""))
const bundledFile = Effect.map(tempDir, (d) => (writeFileSync(`${d}/huntaway`, ""), `${d}/huntaway`))
const live = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, FileSystem.FileSystem | Scope.Scope>, A, never>) =>
  it.live(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(NodeServices.layer)), 30_000)

describe("release checks", () => {
  live("picks_the_highest_version_with_a_server_for_this_platform", function* () {
    const r = yield* check(yield* host(fakeOf([release("v0.1.0"), release("0.10.0"), release("v0.2.0")])))
    eq([r.error, r.latest?.version, r.latest?.notes, r.latest?.newer, r.running], [null, "0.10.0", "notes for 0.10.0", true, "0.1.0"])
    eq([r.latest?.asset.name, r.latest?.asset.sha256], ["huntaway-server-0.10.0-linux-x64.tar.gz", DIGEST.slice(7)])
    eq([r.shell?.package?.name, r.staged], ["huntaway-0.10.0-linux-x64.pacman", null])
    eq(r.bad, [])
  })
  live("a_304_keeps_the_last_list", function* () {
    const fake = fakeOf([release("v0.3.0-rc.1", true), release("v0.2.0")])
    const h = yield* host(fake)
    yield* h.releases.check
    fake.releases = [release("v0.9.0")]
    let r = yield* check(h)
    eq([fake.notModified, r.latest?.version, r.error], [1, "0.2.0", null])
    yield* setPre(h, true)
    r = yield* check(h)
    eq([fake.notModified, r.latest?.version], [2, "0.3.0-rc.1"])
    fake.etag = '"two"'
    is((yield* check(h)).latest?.version, "0.9.0")
  })
  live("a_failed_check_keeps_the_last_result", function* () {
    const fake = fakeOf([release("v0.2.0")])
    const h = yield* host(fake)
    yield* h.releases.check
    fake.fail = [500, {}]
    let r = yield* check(h)
    eq([r.latest?.version, r.error, r.rate_limit_reset], ["0.2.0", "GitHub answered 500 Internal Server Error: nope", null])
    fake.fail = [403, { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1793491200" }]
    r = yield* check(h)
    eq([r.latest?.version, r.rate_limit_reset], ["0.2.0", "2026-11-01T00:00:00Z"])
    has(r.error ?? "", "rate limit")
    fake.fail = [403, { "x-ratelimit-remaining": "12" }]
    r = yield* check(h)
    eq([r.error, r.rate_limit_reset], ["GitHub answered 403 Forbidden: nope", null])
    fake.fail = null
    is((yield* check(h)).error, null)
  })
  live("a_manifest_that_cant_be_read_fails_the_check", function* () {
    const fake = fakeOf([release("v0.3.0")])
    const h = yield* host(fake)
    let r = yield* check(h)
    eq([r.latest?.version, r.shell?.outdated], ["0.3.0", true])
    relist(fake, [release("v0.4.0"), release("v0.3.0")])
    fake.manifestFail = [500, {}]
    r = yield* check(h)
    eq([r.latest?.version, r.shell?.outdated, r.error], ["0.3.0", true, "reading huntaway-0.4.0-release.json: GitHub answered 500 Internal Server Error: nope"])
    fake.manifestFail = [429, { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1793491200" }]
    r = yield* check(h)
    eq([r.latest?.version, r.rate_limit_reset], ["0.3.0", "2026-11-01T00:00:00Z"])
    fake.manifestFail = null
    yield* h.releases.check
    r = yield* check(h)
    eq([r.latest?.version, r.shell?.outdated, r.error, r.rate_limit_reset, fake.manifests], ["0.4.0", true, null, null, 4])
  })
  live("the_prerelease_setting_checks_again", function* () {
    const fake = fakeOf([release("v0.3.0-beta.1", true), release("v0.2.0")])
    const h = yield* host(fake)
    is((yield* check(h)).latest?.version, "0.2.0")
    const queue = yield* events(h)
    yield* Context.get(h.context, HostSettings).update({ release_prereleases: true })
    for (;;) if ((yield* Queue.take(queue)).type === "release_checked") break
    eq([(yield* status(h)).latest?.version, fake.notModified], ["0.3.0-beta.1", 1])
  })
  live("off_without_the_flag", function* () {
    const h = yield* host(fakeOf(), { releaseRepo: null })
    eq([yield* h.releases.status, yield* tagOf(h.releases.check)], [null, "Unavailable"])
  })
})

const refused = (bytes: Uint8Array, error: string, options: { readonly serve?: Serve; readonly digest?: string } = {}) =>
  Effect.gen(function* () {
    const fake = fakeOf()
    const r = served(fake, "v0.2.0", bytes, options.serve)
    fake.releases = [options.digest === undefined ? r : { ...r, assets: [{ ...r.assets[0], digest: options.digest }] }]
    const h = yield* host(fake)
    const d = yield* checkWait(h)
    is(d.phase, "failed")
    has(d.error ?? "", error)
    const s = yield* status(h)
    eq(yield* entries(h), [])
    eq([s.download?.phase, s.staged, s.download?.error], ["failed", null, d.error])
    return { fake, h }
  })
const refuseCase = (name: string, opts: Parameters<typeof tarball>[1], msg: string, serve?: Serve) =>
  live(name, function* () {
    yield* refused(tarball("0.2.0", opts), msg, serve === undefined ? {} : { serve })
  })

describe("staging", () => {
  live("a_newer_release_is_staged_in_the_background", function* () {
    const { fake, h } = yield* servedHost()
    eq(yield* checkWait(h), { phase: "staged", error: null })
    const r = yield* status(h)
    eq(yield* entries(h), ["0.2.0", "state.json"])
    eq([(yield* state(h)).staged, r.staged, r.download], ["0.2.0", "0.2.0", null])
    yield* h.releases.check
    is(fake.downloads, 1)
  })
  live("a_wrong_digest_leaves_nothing_behind_and_is_tried_again", function* () {
    const bytes = tarball("0.2.0")
    const { fake, h } = yield* refused(bytes, "has sha256", { digest: DIGEST })
    relist(fake, [served(fake, "v0.2.0", bytes)])
    is((yield* checkWait(h)).phase, "staged")
  })
  refuseCase("a_cut_off_download_leaves_nothing_behind", {}, "cut off", "cut")
  refuseCase("entries_outside_the_folder_are_refused", { extra: ["huntaway-server-0.2.0-linux-x64/../evil"] }, "outside its folder")
  refuseCase("links_are_refused", { link: true }, "isn't a file or a folder")
  live("a_server_that_fails_its_smoke_test_is_refused", function* () {
    yield* refused(tarball("0.2.0", { script: "echo broken >&2; exit 3" }), "--version failed with exit status: 3: broken")
    yield* refused(tarball("0.2.0", { script: "echo huntaway 0.1.9" }), 'printed "huntaway 0.1.9", not 0.2.0')
    yield* refused(tarball("0.2.0", { ui: false }), "doesn't have huntaway, ia-shim and ui/index.html")
  })
  live("one_download_at_a_time", function* () {
    const go = yield* Deferred.make<void>()
    const { fake, h } = yield* servedHost("v0.2.0", go)
    const queue = yield* events(h)
    for (let i = 0; i < 3; i++) yield* h.releases.check
    const r = yield* status(h)
    eq([r.download?.version, r.download?.phase, r.staged], ["0.2.0", "downloading", null])
    yield* Deferred.succeed(go, undefined)
    eq([(yield* finished(queue)).phase, fake.downloads], ["staged", 1])
  })
  live("a_release_found_during_a_download_is_downloaded_after_it", function* () {
    const go = yield* Deferred.make<void>()
    const { fake, h } = yield* servedHost("v0.2.0", go)
    const queue = yield* events(h)
    yield* h.releases.check
    relist(fake, [served(fake, "v0.3.0", tarball("0.3.0"))])
    is((yield* check(h)).download?.version, "0.2.0")
    yield* Deferred.succeed(go, undefined)
    yield* finished(queue)
    yield* finished(queue)
    is((yield* status(h)).staged, "0.3.0")
    eq(yield* entries(h), ["0.3.0", "state.json"])
  })
  live("a_staged_prerelease_is_unstaged_once_prereleases_are_off", function* () {
    const fake = fakeOf()
    fake.releases = [{ ...served(fake, "v0.3.0-rc.1", tarball("0.3.0-rc.1")), prerelease: true }, served(fake, "v0.2.0", tarball("0.2.0"))]
    const h = yield* host(fake)
    yield* setPre(h, true)
    eq([(yield* checkWait(h)).phase, (yield* status(h)).staged], ["staged", "0.3.0-rc.1"])
    yield* setPre(h, false)
    yield* checkWait(h)
    const r = yield* status(h)
    eq([r.latest?.version, r.staged], ["0.2.0", "0.2.0"])
    eq(yield* entries(h), ["0.2.0", "state.json"])
  })
  live("a_staged_release_taken_down_is_unstaged_but_not_on_a_failed_check", function* () {
    const { fake, h } = yield* servedHost()
    is((yield* checkWait(h)).phase, "staged")
    fake.fail = [500, {}]
    is((yield* check(h)).staged, "0.2.0")
    fake.fail = null
    relist(fake, [])
    is((yield* check(h)).staged, null)
    eq(yield* entries(h), ["state.json"])
  })
  live("a_newer_release_replaces_an_unused_staged_one", function* () {
    const { fake, h } = yield* servedHost()
    yield* checkWait(h)
    relist(fake, [served(fake, "v0.3.0", tarball("0.3.0")), served(fake, "v0.2.0", tarball("0.2.0"))])
    eq([(yield* checkWait(h)).phase, (yield* status(h)).staged], ["staged", "0.3.0"])
    eq(yield* entries(h), ["0.3.0", "state.json"])
  })
  live("a_bad_version_isnt_offered_or_staged", function* () {
    const fake = fakeOf()
    fake.releases = [served(fake, "v0.3.0", tarball("0.3.0")), served(fake, "v0.2.0", tarball("0.2.0"))]
    const h = yield* host(fake)
    yield* write(h, { bad: ["0.3.0"] })
    yield* checkWait(h)
    const r = yield* status(h)
    eq([r.latest?.version, r.staged, yield* tagOf(h.releases.update("0.3.0"))], ["0.2.0", "0.2.0", "Invalid"])
    eq(r.bad, ["0.3.0"])
  })
})

const updateFromApp = (config: Partial<ServerConfigShape>) =>
  Effect.gen(function* () {
    const h = yield* host(fakeOf(), config)
    serverFiles(`${h.app}/0.2.0`, "echo huntaway 0.2.0")
    yield* write(h, { staged: "0.2.0" })
    yield* runJob(h, h.releases.update("0.2.0"))
    return (yield* Ref.get(h.execs))[0]?.env
  })

describe("Update", () => {
  live("update_restarts_onto_a_staged_version", function* () {
    const { h } = yield* servedHost()
    yield* checkWait(h)
    const queue = yield* events(h)
    yield* h.releases.update("0.2.0")
    is(yield* tagOf(h.releases.update("0.2.0")), "Conflict")
    const { phases, error } = yield* jobFails(queue)
    eq(phases, ["restarting", "failed"])
    is(error, `failed to exec ${h.app}/0.2.0/huntaway: ${NOT_SUPERVISED}`)
    const [[exec], s] = [yield* Ref.get(h.execs), yield* state(h)]
    eq([exec?.state.trying, s.trying, s.staged], ["0.2.0", null, "0.2.0"])
  })
  live("a_tarball_servers_update_passes_itself_for_roll_back", function* () {
    eq(yield* updateFromApp({ bundledServer: null }), [["HUNTAWAY_BUNDLED_SERVER", "/usr/lib/huntaway/huntaway"]])
    eq(yield* updateFromApp({}), [])
  })
  live("update_waits_for_the_background_download", function* () {
    const go = yield* Deferred.make<void>()
    const { fake, h } = yield* servedHost("v0.2.0", go)
    yield* h.releases.check
    const { phases, error } = yield* runJob(h, Effect.andThen(h.releases.update("0.2.0"), Deferred.succeed(go, undefined)))
    eq(phases, ["downloading", "verifying", "installing", "restarting", "failed"])
    is(fake.downloads, 1)
    assert.isTrue(error.endsWith(`0.2.0/huntaway: ${NOT_SUPERVISED}`), error)
    const log = (yield* Context.get(h.context, Restarts).current)?.log ?? ""
    assert.isTrue(log.includes("Downloading 0.2.0") && log.includes("Checking its sha256"), log)
  })
  live("update_downloads_first_when_the_background_download_failed", function* () {
    const { fake, h } = yield* servedHost("v0.2.0", "cut")
    is((yield* checkWait(h)).phase, "failed")
    let job = yield* runJob(h, h.releases.update("0.2.0"))
    eq(job.phases, ["downloading", "failed"])
    has(job.error, "cut off")
    for (const file of fake.files.values()) file.serve = "whole"
    job = yield* runJob(h, h.releases.update("v0.2.0"))
    eq(job.phases, ["downloading", "verifying", "installing", "restarting", "failed"])
    eq([fake.downloads, (yield* state(h)).staged], [3, "0.2.0"])
  })
  live("update_refuses_what_it_cant_update_to", function* () {
    const { h } = yield* servedHost()
    is(yield* tagOf(h.releases.update("0.2.0")), "Invalid")
    yield* checkWait(h)
    for (const [v, why] of Object.entries({ "0.1.0": "isn't older", "0.0.1": "isn't older", "0.9.0": "isn't the latest", nope: "isn't a version" }))
      has(yield* whyOf(h.releases.update(v)), why, v)
  })
  live("a_hubs_update_checks_for_its_version_and_restarts_onto_it", function* () {
    const { h } = yield* servedHost()
    const queue = yield* events(h)
    eq(yield* h.releases.updateFromHub("0.2.0"), { ok: true, version: "0.2.0" })
    const { phases, error } = yield* jobFails(queue)
    assert.isTrue(phases.includes("restarting"), String(phases))
    assert.isTrue(error.endsWith(`0.2.0/huntaway: ${NOT_SUPERVISED}`), error)
  })
  live("a_hubs_update_refuses_what_a_release_host_cant_go_to", function* () {
    const fake = fakeOf()
    fake.releases = [served(fake, "v0.3.0", tarball("0.3.0")), release("v0.2.0")]
    const h = yield* host(fake)
    eq([yield* h.releases.updateFromHub("0.1.0"), (yield* status(h)).checked_at], [{ ok: true, up_to_date: true }, null])
    for (const [v, why] of Object.entries({ "0.0.9": "newer than the board's 0.0.9", nope: "isn't a version", "0.2.0": "the latest release is 0.3.0" }))
      has(yield* whyOf(h.releases.updateFromHub(v)), why, v)
    is(yield* Context.get(h.context, Restarts).current, null)
  })
  live("an_update_that_cant_back_up_the_database_doesnt_go_ahead", function* () {
    const { h } = yield* servedHost()
    yield* checkWait(h)
    blockBackups(h)
    const { phases, error } = yield* runJob(h, h.releases.update("0.2.0"))
    const s = yield* state(h)
    eq(phases, ["failed"])
    eq([s.trying, s.staged, s.current], [null, "0.2.0", null])
    assert.isTrue(error.startsWith("couldn't back up the database before switching to 0.2.0, so it didn't go ahead: "), error)
  })
})

const hostAt = (
  config: Partial<ServerConfigShape>,
  running: string,
  versions: ReadonlyArray<string>,
  initial: Partial<Installed>,
  prepare?: (app: string) => void,
) =>
  Effect.gen(function* () {
    const tmp = yield* tempDir
    const dir = yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.realPath(tmp))
    for (const v of [...versions, running]) serverFiles(`${dir}/app/${v}`, `echo huntaway ${v}`)
    yield* writeInstalled(`${dir}/app`, { ...emptyInstalled, ...initial })
    prepare?.(`${dir}/app`)
    return yield* host(fakeOf(), { version: running, exe: `${dir}/app/${running}/huntaway`, ...config }, dir)
  })

describe("running from app/", () => {
  live("rollback_goes_back_to_the_previous_version", function* () {
    const h = yield* hostAt({}, "0.2.0", ["0.1.5"], { current: "0.2.0", previous: "0.1.5" })
    const r = yield* status(h)
    eq([r.exe, r.rollback_to, r.previous], [`${h.app}/0.2.0/huntaway`, "0.1.5", "0.1.5"])
    const { phases, error } = yield* runJob(h, h.releases.rollback)
    eq(phases, ["restarting", "failed"])
    is(error, `failed to exec ${h.app}/0.1.5/huntaway: ${NOT_SUPERVISED}`)
    const [[exec], after] = [yield* Ref.get(h.execs), yield* state(h)]
    eq([exec?.state.current, exec?.state.previous, after.current, after.previous], ["0.1.5", null, "0.2.0", "0.1.5"])
    eq([exec?.state.bad, after.bad], [["0.2.0"], []])
  })
  live("a_rollback_that_cant_back_up_the_database_doesnt_go_ahead", function* () {
    const h = yield* hostAt({}, "0.2.0", ["0.1.5"], { current: "0.2.0", previous: "0.1.5" })
    blockBackups(h)
    const { phases, error } = yield* runJob(h, h.releases.rollback)
    eq(phases, ["failed"])
    is((yield* state(h)).current, "0.2.0")
    assert.isTrue(error.startsWith("couldn't back up the database before switching to 0.1.5"), error)
  })
  live("rollback_without_a_previous_version_starts_the_bundled_server", function* () {
    const bundled = yield* bundledFile
    let h = yield* hostAt({ bundledServer: bundled }, "0.2.0", [], { current: "0.2.0", previous: "0.1.5" })
    is((yield* status(h)).rollback_to, "bundled")
    is((yield* runJob(h, h.releases.rollback)).error, `failed to exec ${bundled}: ${NOT_SUPERVISED}`)
    const [exec] = yield* Ref.get(h.execs)
    is(exec?.state.current, null)
    eq(exec?.state.bad, ["0.2.0"])
    h = yield* hostAt({ bundledServer: null }, "0.2.0", [], { current: "0.2.0" })
    eq([(yield* status(h)).rollback_to, yield* tagOf(h.releases.rollback)], [null, "Unavailable"])
    is(yield* tagOf((yield* host(fakeOf(), { bundledServer: bundled })).releases.rollback), "Unavailable")
  })
  live("rollback_doesnt_go_back_past_the_apps_own_server", function* () {
    const config = { desktopVersion: "0.4.0", bundledServer: yield* bundledFile }
    const h1 = yield* hostAt(config, "0.5.0", ["0.2.0"], { current: "0.5.0", previous: "0.2.0" })
    const h2 = yield* hostAt(config, "0.5.0", ["0.4.5"], { current: "0.5.0", previous: "0.4.5" })
    eq([(yield* status(h1)).rollback_to, (yield* status(h2)).rollback_to], ["bundled", "0.4.5"])
  })
  live("settling_makes_it_current_and_prunes_app", function* () {
    const h = yield* hostAt({}, "0.2.0", ["0.1.0", "0.1.5", "0.3.0"], {}, (app) => {
      mkdirSync(`${app}/0.4.0.partial`)
      writeFileSync(`${app}/state.json.123.tmp`, "{")
      writeFileSync(`${app}/notes.txt`, "the desktop app's")
      writeFileSync(`${app}/state.json`, '{"current":"0.1.0","previous":"0.1.5","staged":"0.2.0","trying":"0.2.0","bad":["0.0.9"],"shell":{"x":1}}')
    })
    is(yield* h.releases.settle, "0.2.0")
    const s = yield* state(h)
    eq([s.current, s.previous, s.staged, s.trying, s.other], ["0.2.0", "0.1.0", null, null, { shell: { x: 1 } }])
    eq(s.bad, ["0.0.9"])
    eq(yield* entries(h), ["0.1.0", "0.2.0", "notes.txt", "state.json"])
  })
  live("a_server_not_running_from_app_leaves_it_alone_but_forgets_older_versions", function* () {
    const h = yield* host(fakeOf(), { version: "0.1.0" })
    serverFiles(`${h.app}/0.0.5`, "true")
    mkdirSync(`${h.app}/0.3.0.partial`)
    yield* write(h, { current: "0.0.5", previous: "0.0.1", bad: ["0.0.3"] })
    is(yield* h.releases.settle, null)
    const s = yield* state(h)
    eq([s.current, s.previous], [null, null])
    eq(s.bad, ["0.0.3"])
    eq(yield* entries(h), ["0.0.5", "0.3.0.partial", "state.json"])
  })
})
