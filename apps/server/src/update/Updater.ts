import { Context, DateTime, Effect, FileSystem, Layer, Option, Result, Schedule, Schema, Semaphore, Stream } from "effect"
import type { Duration } from "effect"
import { SecureRandom } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { HttpClient, HttpClientRequest } from "effect/http"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Invalid, Unavailable } from "@huntaway/contracts"
import type { Deployed, ServerStatus, UpdateRequest, UpdatesFrom } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { About } from "../settings/About.ts"
import { Releases } from "./Releases.ts"
import { JobFailed, Restarts } from "./Restarts.ts"
import { Service } from "./Service.ts"

const HealthCommit = Schema.fromJsonString(Schema.Struct({ commit: Schema.optional(Schema.NullOr(Schema.String)) }))
const PackageManager = Schema.fromJsonString(Schema.Struct({ packageManager: Schema.optional(Schema.String) }))
const refuse = (reason: string) => new Unavailable({ what: "update", reason })
const lines = (s: string) => (s === "" ? [] : s.replace(/\n$/, "").split("\n"))
const isFile = (fs: FileSystem.FileSystem, path: string) =>
  fs.stat(path).pipe(
    Effect.map((i) => i.type === "File"),
    Effect.orElseSucceed(() => false),
  )

export const onPath = (path: string, program: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    for (const dir of path.split(":").filter(Boolean)) if (yield* isFile(fs, `${dir}/${program}`)) return true
    return false
  })

export const buildsShim = (path: string, serverDir: string) =>
  Effect.gen(function* () {
    return (yield* onPath(path, "cargo")) || !(yield* isFile(yield* FileSystem.FileSystem, `${serverDir}/bin/ia-shim`))
  })

export const pnpmCommand = (path: string, src: string) =>
  Effect.gen(function* () {
    if (yield* onPath(path, "pnpm")) return ["pnpm", []] as const
    const text = yield* (yield* FileSystem.FileSystem).readFileString(`${src}/package.json`).pipe(Effect.option)
    const pinned = Option.isNone(text)
      ? undefined
      : Option.getOrUndefined(yield* Schema.decodeEffect(PackageManager)(text.value).pipe(Effect.option))?.packageManager
    return ["npx", ["--yes", (pinned ?? "pnpm").split("+")[0] ?? "pnpm"]] as const
  })

export class Updater extends Context.Service<Updater>()("huntaway-server/update/Updater", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const proc = yield* Proc
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const http = yield* HttpClient.HttpClient
    const runs = yield* RunRepo
    const restarts = yield* Restarts
    const releases = yield* Releases
    const service = yield* Service
    const bootId = yield* (yield* SecureRandom.SecureRandom).uuidV4()
    const startedAt = DateTime.formatIso(yield* DateTime.now)
    const src = config.sourceDir
    const running = (yield* (yield* About).info).commit
    const updatesFrom: UpdatesFrom | null = src !== null ? "checkout" : config.releaseRepo !== null ? "releases" : null
    let deployed: Deployed | null = null
    const checking = yield* Semaphore.make(1)
    const bundling = yield* Semaphore.make(1)

    const git = (dir: string, args: ReadonlyArray<string>, timeout: Duration.Input = "60 seconds") =>
      proc.run("git", args, { cwd: dir, timeout }).pipe(
        Effect.map((r) => ({ ok: r.code === 0, stdout: r.stdout, stderr: r.stderr })),
        Effect.catch((e) => Effect.succeed({ ok: false, stdout: "", stderr: e.reason })),
      )
    const gitLine = (dir: string, args: ReadonlyArray<string>) => Effect.map(git(dir, args), (o) => (o.ok ? o.stdout.trim() : null))
    const head = (dir: string) => gitLine(dir, ["rev-parse", "HEAD"])
    const branchOf = (dir: string) => gitLine(dir, ["symbolic-ref", "--short", "HEAD"])
    const dirty = (dir: string) => Effect.map(git(dir, ["status", "--porcelain", "--untracked-files=no"]), (o) => o.stdout.trim() !== "")
    const isAncestor = (dir: string, a: string, b: string) => Effect.map(git(dir, ["merge-base", "--is-ancestor", a, b]), (o) => o.ok)
    const commitLog = (dir: string, from: string, to: string) =>
      Effect.map(git(dir, ["log", "--format=%h %s", "-n", "30", `${from}..${to}`]), (o) => lines(o.stdout))

    const status: Effect.Effect<ServerStatus> = Effect.gen(function* () {
      const release = yield* releases.status
      const unit = yield* service.status
      const base = {
        boot_id: bootId,
        started_at: startedAt,
        version: config.version,
        updates_from: updatesFrom,
        source_dir: src,
        running_commit: running,
        running_agents: (yield* runs.active).length,
        restart: yield* restarts.current,
        ...(release === null ? {} : { release }),
        ...(unit === null ? {} : { service: unit }),
      }
      if (src === null) return base
      const now = yield* head(src)
      const checkout = {
        source_commit: now,
        source_branch: yield* branchOf(src),
        dirty: yield* dirty(src),
        new_commits: running !== null && now !== null && running !== now ? yield* commitLog(src, running, now) : [],
      }
      if (config.updateFrom === null) return { ...base, ...checkout }
      const c = deployed?.commit ?? null
      const ahead = running !== null && c !== null && running !== c && (yield* isAncestor(src, running, c))
      return { ...base, ...checkout, update_from: config.updateFrom, deployed, deployed_commits: ahead ? yield* commitLog(src, running, c) : [] }
    })

    const checkDeployed = Effect.gen(function* () {
      const url = config.updateFrom
      if (url === null || src === null) return
      const checkedAt = DateTime.formatIso(yield* DateTime.now)
      const result = yield* Effect.result(
        Effect.gen(function* () {
          const res = yield* http.execute(HttpClientRequest.get(`${url}/api/health`)).pipe(
            Effect.mapError((e) => e.message),
            Effect.timeoutOrElse({ duration: "15 seconds", orElse: () => Effect.fail("timed out") }),
          )
          if (res.status < 200 || res.status >= 300) return yield* Effect.fail(`HTTP status ${res.status} for url (${url}/api/health)`)
          const text = yield* res.text.pipe(Effect.mapError((e) => e.message))
          const c = (yield* Schema.decodeEffect(HealthCommit)(text).pipe(Effect.mapError((e) => e.message))).commit?.trim() ?? ""
          if (c === "") return yield* Effect.fail(`${url} doesn't say which commit it runs (HUNTAWAY_COMMIT, without a checkout)`)
          const has = () => Effect.map(git(src, ["cat-file", "-e", `${c}^{commit}`]), (o) => o.ok)
          if (running !== c && !(yield* has())) {
            const fetched = yield* git(src, ["fetch", "--quiet", "origin"], "120 seconds")
            if (!fetched.ok) return yield* Effect.fail(`git fetch origin failed: ${fetched.stderr.trim()}`)
            if (!(yield* has())) return yield* Effect.fail(`${url} runs ${c.slice(0, 7)}, which isn't on this checkout's origin`)
          }
          return c
        }),
      )
      if (Result.isFailure(result)) yield* Effect.logWarning(`checking ${url} for updates: ${result.failure}`)
      deployed = Result.isSuccess(result)
        ? { commit: result.success, checked_at: checkedAt, error: null }
        : { commit: deployed?.commit ?? null, checked_at: checkedAt, error: result.failure }
    }).pipe(checking.withPermits(1))

    const step = (dir: string, program: string, args: ReadonlyArray<string>, path: string) =>
      Effect.gen(function* () {
        const command = `${program} ${args.join(" ")}`
        yield* restarts.log(`$ ${command}`)
        const failed = (e: { readonly message: string }) => new JobFailed({ reason: `failed to run ${program}: ${e.message}` })
        const handle = yield* spawner
          .spawn(ChildProcess.make(program, args, { cwd: dir, env: { PATH: path }, extendEnv: true, stdin: "ignore" }))
          .pipe(Effect.mapError(failed))
        const toLog = (s: typeof handle.stdout) => s.pipe(Stream.decodeText(), Stream.splitLines, Stream.runForEach(restarts.log), Effect.mapError(failed))
        const [, , code] = yield* Effect.all([toLog(handle.stdout), toLog(handle.stderr), Effect.mapError(handle.exitCode, failed)], { concurrency: 3 })
        if (Number(code) !== 0) return yield* new JobFailed({ reason: `\`${command}\` failed with exit status: ${Number(code)}` })
        return yield* Effect.void
      }).pipe(Effect.scoped, Effect.timeoutOrElse({ duration: "30 minutes", orElse: () => Effect.fail(new JobFailed({ reason: `${program} took too long` })) }))

    const restart = Effect.fn("Updater.restart")(function* (rebuild: boolean) {
      if (rebuild && src === null) return yield* new Unavailable({ what: "rebuild", reason: "source checkout not found; start the server with --source-dir" })
      return yield* restarts.begin(
        Effect.gen(function* () {
          let exe = config.exe
          if (rebuild) {
            if (src === null) return yield* new JobFailed({ reason: "source checkout not found" })
            const cargoBin = `${config.home}/.cargo/bin`
            const hasCargoBin = yield* fs.exists(cargoBin).pipe(Effect.orElseSucceed(() => false))
            const path = hasCargoBin && !config.path.split(":").includes(cargoBin) ? [config.path, cargoBin].filter(Boolean).join(":") : config.path
            yield* restarts.phase("building_ui")
            const [pnpm, pre] = yield* pnpmCommand(path, src)
            yield* step(src, pnpm, [...pre, "install", "--frozen-lockfile", "--filter", "huntaway-server...", "--filter", "huntaway-web..."], path)
            yield* step(src, pnpm, [...pre, "--filter", "huntaway-web", "run", "build"], path)
            yield* restarts.phase("building_server")
            const server = `${src}/apps/server`
            if (yield* buildsShim(path, server)) yield* step(src, "cargo", ["build", "--release", "-p", "ia-shim"], path)
            else yield* restarts.log("no cargo on PATH: using the prebuilt ia-shim in apps/server/bin/")
            exe = `${server}/bin/huntaway`
          }
          if (exe === null) return yield* new JobFailed({ reason: "not started by bin/huntaway, which execs for this server" })
          return yield* restarts.restartInto(exe)
        }).pipe(Effect.provideService(FileSystem.FileSystem, fs)),
      )
    })

    const update = Effect.fn("Updater.update")(function* (request: UpdateRequest) {
      if (updatesFrom === "releases") {
        if (request.version === undefined)
          return yield* new Invalid({ field: "version", reason: "this host updates from releases, and the board didn't say which version it runs" })
        return yield* releases.updateFromHub(request.version)
      }
      const commit = request.commit?.trim() ?? ""
      if (src === null) return yield* refuse("this host isn't running from a source checkout; update it by hand")
      if (commit === "")
        return yield* new Invalid({
          field: "commit",
          reason: "the board runs a release rather than a checkout, so it can't say which commit to update this host to",
        })
      const fromBundle = request.bundle !== undefined && request.branch !== undefined
      if (fromBundle) {
        const current = (yield* branchOf(src)) ?? ""
        if (current !== request.branch) return yield* refuse(`this host's checkout is on ${current}, the hub's on ${request.branch}`)
      }
      if (running !== null && (yield* isAncestor(src, commit, running))) return { ok: true as const, up_to_date: true }
      const branch = fromBundle ? request.branch : yield* branchOf(src)
      if (branch === null) return yield* refuse("this host's checkout isn't on a branch")
      const job = yield* restarts.current
      if (job !== null && job.phase !== "failed") yield* restarts.begin(Effect.void)
      if (yield* dirty(src)) return yield* refuse("this host's checkout has uncommitted changes")
      if (fromBundle) {
        const bytes = Base64.decode(request.bundle.trim())
        if (Result.isFailure(bytes)) return yield* new Invalid({ field: "bundle", reason: `bad bundle: ${bytes.failure.message}` })
        const path = dataDir.file("incoming.bundle")
        yield* fs.writeFile(path, bytes.success).pipe(Effect.mapError((e) => refuse(`writing ${path}: ${e.message}`)))
        const fetched = yield* git(src, ["fetch", "--quiet", path, `refs/heads/${branch}:refs/remotes/hub/${branch}`]).pipe(
          Effect.ensuring(fs.remove(path, { force: true }).pipe(Effect.ignore)),
        )
        if (!fetched.ok) return yield* new Invalid({ field: "bundle", reason: `fetching the hub's bundle failed: ${fetched.stderr.trim()}` })
      } else {
        const fetched = yield* git(src, ["fetch", "--quiet", "origin"], "120 seconds")
        if (!fetched.ok) return yield* refuse(`git fetch origin failed: ${fetched.stderr.trim()}`)
        if (!(yield* isAncestor(src, commit, `origin/${branch}`)))
          return yield* refuse(`${commit.slice(0, 7)} isn't on origin/${branch}; push it, or update this host by hand`)
      }
      if (fromBundle || (yield* head(src)) !== commit) {
        const merged = yield* git(src, ["merge", "--ff-only", commit])
        if (!merged.ok) return yield* refuse(`can't fast-forward ${fromBundle ? `to the hub's ${branch}` : branch}: ${merged.stderr.trim()}`)
      }
      yield* restart(true)
      return { ok: true as const, commit }
    })

    const bodyFor = Effect.fn("Updater.bodyFor")(function* (hostCommit: string | null): Effect.fn.Return<UpdateRequest, Unavailable> {
      if (src !== null) {
        const bundled = yield* bundling.withPermits(1)(
          Effect.gen(function* () {
            const branch = yield* branchOf(src)
            if (branch === null) return yield* refuse("the hub's checkout isn't on a branch")
            const commit = yield* head(src)
            if (commit === null) return yield* refuse("can't read the hub's commit")
            const revs = [branch]
            if (hostCommit !== null && /^[0-9a-f]{40}$/.test(hostCommit) && hostCommit !== commit && (yield* isAncestor(src, hostCommit, commit)))
              revs.push(`^${hostCommit}`)
            const path = dataDir.file("outgoing.bundle")
            const made = yield* git(src, ["bundle", "create", path, ...revs])
            if (!made.ok) return yield* refuse(`git bundle failed: ${made.stderr.trim()}`)
            const bytes = yield* fs.readFile(path).pipe(
              Effect.ensuring(fs.remove(path, { force: true }).pipe(Effect.ignore)),
              Effect.mapError((e) => refuse(`reading ${path}: ${e.message}`)),
            )
            return { branch, commit, bundle: Base64.encode(bytes) }
          }),
        )
        return { ...bundled, version: config.version }
      }
      if (running !== null) return { commit: running, version: config.version }
      if (updatesFrom === "releases") return { version: config.version }
      return yield* refuse("this hub doesn't know which commit it runs (set HUNTAWAY_COMMIT)")
    })

    if (config.updateFrom !== null) {
      if (src === null) yield* Effect.logWarning("--update-from needs a source checkout to update; ignoring it")
      else {
        yield* Effect.logInfo(`following the commit deployed at ${config.updateFrom}`)
        yield* checkDeployed.pipe(Effect.repeat(Schedule.spaced("5 minutes")), Effect.forkScoped)
      }
    }

    return { status, restart, update, bodyFor, checkDeployed }
  }).pipe(Effect.annotateLogs({ module: "update" })),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
