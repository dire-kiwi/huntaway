import { Clock, Context, DateTime, Effect, FiberSet, FileSystem, Layer, Option, Schedule, Schema, Semaphore, Stream, SubscriptionRef } from "effect"
import { Digest } from "effect/crypto"
import { HttpClient, HttpClientRequest } from "effect/http"
import type { HttpClientResponse } from "effect/http"
import { Invalid, Unavailable } from "@huntaway/contracts"
import type { ReleaseDownload, ReleaseStatus, RestartPhase } from "@huntaway/contracts"
import { downloadArchive, unpackArchive } from "../desktop/archiveInstall.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Events } from "../platform/Events.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { complete, readInstalled, runningFromApp, versionDir, writeInstalled } from "./releases/appDir.ts"
import { assetJson, GhMessage, GhReleases, Manifest, offered, pick, rateLimit, shellStatus, statusText, tagVersion, toAsset } from "./releases/github.ts"
import type { Asset, GhRelease, Latest } from "./releases/github.ts"
import { chooseAtStartup, isBad, notRolledBack, rolledBack, sameInstalled, settled, superseded, toPrune } from "./releases/installed.ts"
import type { Installed } from "./releases/installed.ts"
import { compare, olderThan, parseLoose, parseVersion, versionString } from "./releases/semver.ts"
import { checkEntries, checkTypes, printsVersion } from "./releases/tarball.ts"
import { JobFailed, Restarts } from "./Restarts.ts"
import { quoted, Supervisor } from "./Supervisor.ts"

const OFF = "this server doesn't update from releases (start it with --release-updates OWNER/REPO)"
type Checked = {
  readonly etag: string | null
  readonly releases: ReadonlyArray<GhRelease> | null
  readonly latest: Latest | null
  readonly checkedAt: string | null
  readonly error: string | null
  readonly rateLimitReset: string | null
}
type Download = Omit<ReleaseDownload, "phase"> & { readonly phase: ReleaseDownload["phase"] | "staged" }

const isActive = (d: Download | null) => d !== null && (d.phase === "downloading" || d.phase === "verifying" || d.phase === "installing")
const reported = (d: Download | null): ReleaseDownload | null => (d === null || d.phase === "staged" ? null : { ...d, phase: d.phase })

class CheckFailed extends Schema.TaggedError<CheckFailed, { readonly brand: unique symbol }>()("CheckFailed", {
  reason: Schema.String,
  rateLimitReset: Schema.NullOr(Schema.String),
}) {}
const checkFailed = (reason: string, rateLimitReset: string | null = null) => new CheckFailed({ reason, rateLimitReset })
const jobFail = (reason: string) => new JobFailed({ reason })
const badVersion = (reason: string) => new Invalid({ field: "version", reason })

const refused = (res: HttpClientResponse.HttpClientResponse) =>
  Effect.gen(function* () {
    const limited = rateLimit(res.status, res.headers)
    if (limited !== null)
      return checkFailed(`GitHub's rate limit for release checks is used up${limited.reset === null ? "" : ` until ${limited.reset}`}`, limited.reset)
    const body = yield* Schema.decodeEffect(GhMessage)(yield* res.text.pipe(Effect.orElseSucceed(() => ""))).pipe(Effect.option)
    return checkFailed(`GitHub answered ${statusText(res.status)}${Option.isSome(body) ? `: ${body.value.message}` : ""}`)
  })

export class Releases extends Context.Service<Releases>()("huntaway-server/update/Releases", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const http = yield* HttpClient.HttpClient
    const proc = yield* Proc
    const events = yield* Events
    const settings = yield* HostSettings
    const restarts = yield* Restarts
    const digest = yield* Digest.Digest
    const app = dataDir.file("app")
    const repo = config.releaseRepo
    const running = parseVersion(config.version) ?? { major: 0, minor: 0, patch: 0, pre: [], build: "" }
    const exe = config.exe
    let last: Checked = { etag: null, releases: null, latest: null, checkedAt: null, error: null, rateLimitReset: null }
    const checking = yield* Semaphore.make(1)
    const staging = yield* Semaphore.make(1)
    const stateLock = yield* Semaphore.make(1)
    const download = yield* SubscriptionRef.make<{ readonly d: Download | null; readonly n: number }>({ d: null, n: 0 })
    const background = yield* FiberSet.make()

    const withFs = Effect.provideService(FileSystem.FileSystem, fs)
    const read = readInstalled(app).pipe(withFs)
    const isComplete = (dir: string) => complete(dir).pipe(withFs)
    const fromApp = runningFromApp(app, exe).pipe(withFs)
    const readAppEntries = fs.readDirectory(app).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
    const removeDir = (dir: string) =>
      fs.remove(dir, { recursive: true, force: true }).pipe(Effect.catch((e) => Effect.logWarning(`removing ${dir}: ${e.message}`)))
    const change = (f: (s: Installed) => Installed) =>
      stateLock.withPermits(1)(
        Effect.gen(function* () {
          const old = yield* read
          const next = f(old)
          if (!sameInstalled(next, old))
            yield* writeInstalled(app, next).pipe(
              withFs,
              Effect.mapError((e) => jobFail(`writing ${app}/state.json: ${e.message}`)),
            )
          return [old, next] as const
        }),
      )

    const stagedOf = (s: Installed) =>
      Effect.gen(function* () {
        const dir = s.staged !== null && !isBad(s, s.staged) ? versionDir(app, s.staged) : null
        return dir !== null && (yield* isComplete(dir)) ? s.staged : null
      })
    const isStaged = (v: string) => Effect.flatMap(read, stagedOf).pipe(Effect.map((s) => s === v))
    const prereleases = Effect.map(settings.get, (s) => s.release_prereleases)

    const request = (url: string, headers: Record<string, string> = {}) =>
      http.execute(HttpClientRequest.get(url, { headers: { "user-agent": `huntaway/${config.version}`, ...headers } })).pipe(
        Effect.mapError((e) => checkFailed(`asking ${url}: ${e.message}`)),
        Effect.timeoutOrElse({ duration: "30 seconds", orElse: () => Effect.fail(checkFailed(`asking ${url}: timed out`)) }),
      )

    const checkWith = (from: Checked) =>
      Effect.gen(function* () {
        if (repo === null) return yield* checkFailed(OFF)
        const headers: Record<string, string> = {
          accept: "application/vnd.github+json",
          "x-github-api-version": "2022-11-28",
          ...(from.etag !== null && from.releases !== null ? { "if-none-match": from.etag } : {}),
        }
        const res = yield* request(`${config.releaseApi}/repos/${repo}/releases?per_page=20`, headers)
        let etag: string | null
        let releases: ReadonlyArray<GhRelease>
        if (res.status === 304) {
          if (from.releases === null) return yield* checkFailed("GitHub said the releases hadn't changed, but there's no earlier list")
          ;[etag, releases] = [from.etag, from.releases]
        } else if (res.status >= 200 && res.status < 300) {
          etag = res.headers["etag"] ?? null
          const text = yield* res.text.pipe(Effect.mapError((e) => checkFailed(`reading the releases: ${e.message}`)))
          releases = yield* Schema.decodeEffect(GhReleases)(text).pipe(Effect.mapError((e) => checkFailed(`reading the releases: ${e.message}`)))
        } else return yield* yield* refused(res)
        const picked = pick(releases, config.platform, yield* prereleases, (yield* read).bad)
        if (picked === null) return { etag, releases, latest: null }
        const name = `huntaway-${tagVersion(picked.release.tag_name)}-release.json`
        const manifestAsset = (picked.release.assets ?? []).find((a) => a.name === name)
        const b = from.latest
        const kept = b !== null && compare(b.version, picked.version) === 0 && b.release.tag_name === picked.release.tag_name ? b.manifest : null
        const manifest =
          manifestAsset === undefined
            ? null
            : (kept ??
              (yield* Effect.gen(function* () {
                const mres = yield* request(manifestAsset.browser_download_url)
                if (mres.status < 200 || mres.status >= 300) return yield* yield* refused(mres)
                const mtext = yield* mres.text.pipe(Effect.mapError((e) => checkFailed(e.message)))
                return yield* Schema.decodeEffect(Manifest)(mtext).pipe(Effect.mapError((e) => checkFailed(e.message)))
              }).pipe(Effect.mapError((e) => checkFailed(`reading ${name}: ${e.reason}`, e.rateLimitReset)))))
        return { etag, releases, latest: { ...picked, manifest } }
      })

    const offeredNow = Effect.gen(function* () {
      if (repo === null || last.checkedAt === null || last.error !== null) return null
      return offered(last.releases ?? [], config.platform, yield* prereleases, (yield* read).bad).map((o) => o.version)
    })

    const unstageUnpicked = Effect.gen(function* () {
      const still = yield* offeredNow
      if (still === null) return
      const [old, next] = yield* change((s) => {
        const sv = s.staged === null ? null : parseVersion(s.staged)
        return s.staged === null || (sv !== null && still.some((o) => compare(o, sv) === 0)) ? s : { ...s, staged: null }
      })
      if (old.staged === null || next.staged !== null) return
      yield* Effect.logInfo(`unstaging release ${old.staged}, which the last check didn't offer`)
      const dir = versionDir(app, old.staged)
      if (dir !== null && ![next.current, next.previous, next.trying].includes(old.staged)) yield* removeDir(dir)
    }).pipe(Effect.catch((e) => Effect.logWarning(`unstaging a release: ${e.reason}`)))

    const setDownload = (f: (d: Download | null) => Download | null) =>
      SubscriptionRef.updateAndGet(download, ({ d, n }) => ({ d: f(d), n: n + 1 })).pipe(
        Effect.flatMap(({ d }) => events.emit({ type: "release_download", download: reported(d) })),
      )
    const setPhase = (phase: Download["phase"], error: string | null = null) => setDownload((d) => (d === null ? d : { ...d, phase, error }))

    const stageInto = (partial: string, version: string, asset: Asset) =>
      Effect.gen(function* () {
        const dest = versionDir(app, version)
        if (dest === null) return yield* jobFail(`${quoted(version)} isn't a version`)
        if ((yield* fromApp) === version) return yield* jobFail(`${version} is the version running`)
        yield* Effect.forEach(
          (yield* readAppEntries).filter((e) => e.endsWith(".partial")),
          (e) => removeDir(`${app}/${e}`),
          { concurrency: 1, discard: true },
        )
        yield* fs.makeDirectory(partial, { recursive: true }).pipe(Effect.mapError((e) => jobFail(`making ${partial}: ${e.message}`)))
        const tarball = `${partial}/download.tar.gz`
        let emitted = yield* Clock.currentTimeMillis
        const { sha256 } = yield* downloadArchive(
          { fs, client: http, digest },
          {
            url: asset.url,
            to: tarball,
            headers: { "user-agent": `huntaway/${config.version}` },
            stallTimeout: "60 seconds",
            fallbackTotal: asset.size > 0 ? asset.size : null,
            checkContentLength: true,
            httpError: (s) => `${asset.url} answered ${statusText(s)}`,
            onTotal: (total) => setDownload((d) => (d === null ? d : { ...d, total })),
            onProgress: (bytes) =>
              Effect.flatMap(Clock.currentTimeMillis, (at) =>
                at - emitted > 500
                  ? ((emitted = at), setDownload((d) => (d === null ? d : { ...d, bytes })))
                  : SubscriptionRef.update(download, ({ d, n }) => ({ d: d === null ? d : { ...d, bytes }, n })),
              ),
          },
        ).pipe(Effect.mapError((e) => jobFail(`downloading ${asset.name}: ${e.reason}`)))
        yield* setPhase("verifying")
        if (sha256.toLowerCase() !== asset.sha256.toLowerCase())
          return yield* jobFail(`${asset.name} has sha256 ${sha256}, not the ${asset.sha256} GitHub lists for it`)
        const wrapBad = (why: string | null) => (why === null ? null : `${asset.name} can't be unpacked: ${why}`)
        yield* unpackArchive(
          { fs, proc },
          {
            archive: tarball,
            destDir: partial,
            format: "tar.gz",
            stripComponents: 1,
            timeout: "300 seconds",
            checkList: (out) => wrapBad(checkEntries(out)),
            checkVerbose: (out) => wrapBad(checkTypes(out)),
            onBeforeExtract: setPhase("installing"),
          },
        ).pipe(Effect.mapError((e) => jobFail(e.reason)))
        yield* fs.remove(tarball).pipe(Effect.ignore)
        if (!(yield* isComplete(partial))) return yield* jobFail(`${asset.name} doesn't have huntaway, ia-shim and ui/index.html`)
        const bin = `${partial}/huntaway`
        const r = yield* proc
          .run(bin, ["--version"], { timeout: "30 seconds", stdin: "" })
          .pipe(Effect.mapError((e) => jobFail(`running ${bin} --version: ${e.reason}`)))
        if (r.code !== 0) return yield* jobFail(`huntaway --version failed with exit status: ${r.code}: ${r.stderr.trim()}`)
        if (!printsVersion(r.stdout, version)) return yield* jobFail(`huntaway --version printed ${quoted(r.stdout.trim())}, not ${version}`)
        const [old, next] = yield* stateLock.withPermits(1)(
          Effect.gen(function* () {
            yield* fs.remove(dest, { recursive: true, force: true })
            yield* fs.rename(partial, dest)
            const s = yield* read
            const staged = { ...s, staged: version }
            yield* writeInstalled(app, staged).pipe(withFs)
            return [s, staged] as const
          }).pipe(Effect.mapError((e) => jobFail(`staging ${dest}: ${e.message}`))),
        )
        if (old.staged !== null && old.staged !== version && ![next.current, next.previous, next.trying].includes(old.staged)) {
          const dir = versionDir(app, old.staged)
          if (dir !== null) yield* Effect.andThen(Effect.logInfo(`removing ${dir}, which ${version} replaces`), removeDir(dir))
        }
        return yield* Effect.logInfo(`release ${version} is staged`)
      })

    const stageLatest: Effect.Effect<void> = Effect.gen(function* () {
      const l = last.latest
      if (l === null || compare(l.version, running) <= 0) return
      const asset = toAsset(l.asset)
      const version = versionString(l.version)
      if (asset !== null && (yield* startDownload(version, asset)) === "Started") yield* Effect.logInfo(`downloading release ${version}`)
    })

    const startDownload = (version: string, asset: Asset) =>
      Effect.gen(function* () {
        if (!(yield* Semaphore.takeIfAvailable(staging, 1))) return "Busy" as const
        if (yield* isStaged(version)) {
          yield* Semaphore.release(staging, 1)
          return "Staged" as const
        }
        yield* setDownload(() => ({ version, phase: "downloading", bytes: 0, total: asset.size > 0 ? asset.size : null, error: null }))
        const partial = `${app}/${version}.partial`
        yield* FiberSet.run(
          background,
          stageInto(partial, version, asset).pipe(
            Effect.matchEffect({
              onSuccess: () => setPhase("staged"),
              onFailure: (e) =>
                Effect.logWarning(`staging release ${version}: ${e.reason}`).pipe(
                  Effect.andThen(removeDir(partial)),
                  Effect.andThen(setPhase("failed", e.reason)),
                ),
            }),
            Effect.ensuring(Semaphore.release(staging, 1)),
            Effect.andThen(
              Effect.gen(function* () {
                yield* unstageUnpicked
                if (last.latest !== null && versionString(last.latest.version) !== version) yield* stageLatest
              }),
            ),
          ),
        )
        return "Started" as const
      })

    const check = checking.withPermits(1)(
      Effect.gen(function* () {
        const checkedAt = DateTime.formatIso(yield* DateTime.now)
        const result = yield* Effect.result(checkWith(last))
        if (result._tag === "Failure") yield* Effect.logWarning(`checking ${repo} for releases: ${result.failure.reason}`)
        last =
          result._tag === "Success"
            ? { ...result.success, checkedAt, error: null, rateLimitReset: null }
            : { ...last, checkedAt, error: result.failure.reason, rateLimitReset: result.failure.rateLimitReset }
        yield* unstageUnpicked
        yield* events.emit({ type: "release_checked" })
        yield* stageLatest
      }),
    )

    const beforeSwitch = (to: string | null) =>
      Effect.gen(function* () {
        const target = to ?? "unknown"
        const why = yield* Effect.gen(function* () {
          yield* fs.makeDirectory(dataDir.backups, { recursive: true, mode: 0o700 }).pipe(Effect.mapError((e) => e.message))
          const size = yield* fs.stat(dataDir.database).pipe(
            Effect.map((i) => Number(i.size)),
            Effect.orElseSucceed(() => 0),
          )
          const df = yield* proc.run("df", ["-Pk", dataDir.backups], { timeout: "10 seconds" }).pipe(Effect.option)
          const free = Option.isSome(df) && df.value.code === 0 ? Number(df.value.stdout.trim().split("\n")[1]?.trim().split(/\s+/)[3]) * 1024 : Number.NaN
          if (Number.isFinite(free) && free < size)
            return yield* Effect.fail(`not enough room in ${dataDir.backups} for a copy of the database (${size} bytes)`)
          return yield* Effect.void
        }).pipe(Effect.flip, Effect.option)
        if (Option.isNone(why)) return yield* Effect.void
        if (config.skipDbBackup)
          return yield* Effect.logWarning(`couldn't make room for a backup before switching to ${target}, going on (--skip-db-backup): ${why.value}`)
        return yield* jobFail(
          `couldn't back up the database before switching to ${target}, so it didn't go ahead: ${why.value}; start with --skip-db-backup to go on without one`,
        )
      })

    const restartOnto = (v: string) =>
      Effect.gen(function* () {
        const dir = versionDir(app, v)
        if (dir === null) return yield* jobFail("not a version")
        yield* beforeSwitch(v)
        const [old] = yield* change((s) => ({ ...s, trying: v }))
        const env: ReadonlyArray<readonly [string, string]> =
          repo !== null && config.bundledServer === null && exe !== null && (yield* fromApp) === null ? [["HUNTAWAY_BUNDLED_SERVER", exe]] : []
        const failed = yield* Effect.flip(restarts.restartInto(`${dir}/huntaway`, env))
        yield* change((s) => (s.trying === v ? { ...s, trying: old.trying } : s))
        return yield* failed
      })

    const waitForStaging = (v: string, asset: Asset | null) =>
      Effect.gen(function* () {
        let started = false
        let logged: readonly [string, number] | null = null
        for (;;) {
          if (yield* isStaged(v)) return yield* Effect.void
          const { d, n: seen } = yield* SubscriptionRef.get(download)
          const ours = d !== null && d.version === v ? d : null
          if (ours !== null && isActive(ours)) {
            const tenth = ours.total !== null && ours.total > 0 ? Math.floor((ours.bytes * 10) / ours.total) : 0
            if (logged === null || logged[0] !== ours.phase) {
              const p: RestartPhase = ours.phase === "verifying" || ours.phase === "installing" ? ours.phase : "downloading"
              yield* restarts.phase(p)
              yield* restarts.log(
                ours.phase === "downloading"
                  ? `Downloading ${v}${ours.total === null ? "" : ` (${(ours.total / 1e6).toFixed(1)} MB)`}`
                  : ours.phase === "verifying"
                    ? "Checking its sha256 and what it holds"
                    : `Unpacking it into ${app}/${v}, and checking that it runs`,
              )
            } else if (logged[1] !== tenth && ours.total !== null)
              yield* restarts.log(`${tenth}0% (${(ours.bytes / 1e6).toFixed(1)} MB of ${(ours.total / 1e6).toFixed(1)} MB)`)
            logged = [ours.phase, tenth]
            yield* SubscriptionRef.changes(download).pipe(
              Stream.filter((x) => x.n > seen),
              Stream.runHead,
            )
            continue
          }
          if (ours !== null && started) return yield* jobFail(ours.error ?? `${v} wasn't staged`)
          const pv = parseVersion(v)
          if (pv === null) return yield* jobFail(`${quoted(v)} isn't a version`)
          const offers = yield* offeredNow
          if (offers !== null && !offers.some((o) => compare(o, pv) === 0))
            return yield* jobFail(`${v} isn't offered any more (prereleases were turned off, or the release was taken down)`)
          if (asset === null) return yield* jobFail(`${v} isn't staged any more; check for releases again`)
          const r = yield* startDownload(v, asset)
          if (r === "Started") started = true
          else if (r === "Staged") return yield* Effect.void
          else {
            const other = (yield* SubscriptionRef.get(download)).d
            if (other === null || !isActive(other) || other.version !== v) {
              if (other !== null && isActive(other)) yield* restarts.log(`Waiting for the download of ${other.version} to finish`)
              yield* staging.withPermits(1)(Effect.void)
            }
          }
        }
      })

    const off = new Unavailable({ what: "release updates", reason: OFF })

    const update = Effect.fn("Releases.update")(function* (version: string) {
      if (repo === null) return yield* off
      const parsed = parseLoose(version)
      if (parsed === null) return yield* badVersion(`${quoted(version)} isn't a version`)
      if (compare(parsed, running) <= 0) return yield* badVersion(`this server runs ${config.version}, which isn't older than ${versionString(parsed)}`)
      const v = versionString(parsed)
      if (isBad(yield* read, v)) return yield* badVersion(`${v} was rolled back from or didn't start, so it isn't offered again`)
      const asset = last.latest !== null && compare(last.latest.version, parsed) === 0 ? toAsset(last.latest.asset) : null
      if (asset === null && !(yield* isStaged(v))) return yield* badVersion(`${v} isn't the latest release; check for releases again`)
      return yield* restarts.begin(Effect.andThen(waitForStaging(v, asset), restartOnto(v)))
    })

    const updateFromHub = Effect.fn("Releases.updateFromHub")(function* (version: string) {
      const target = parseLoose(version)
      if (target === null) return yield* badVersion(`the board's version ${quoted(version)} isn't a version`)
      const c = compare(target, running)
      if (c === 0) return { ok: true as const, up_to_date: true }
      if (c < 0) return yield* badVersion(`this host runs ${config.version}, which is newer than the board's ${versionString(target)}`)
      const v = versionString(target)
      if ((last.latest === null || compare(last.latest.version, target) !== 0) && !(yield* isStaged(v))) {
        yield* check
        const newer = last.latest?.version ?? null
        if (newer !== null && compare(newer, target) > 0 && !(yield* isStaged(v)))
          return yield* badVersion(
            `the latest release is ${versionString(newer)}, newer than the board's ${v}: update the board first, or this host from its own board`,
          )
      }
      yield* update(v)
      return { ok: true as const, version: v }
    })

    const rollbackTarget = Effect.gen(function* () {
      const current = yield* fromApp
      if (current === null || repo === null) return null
      const s = yield* read
      const desktop = config.desktopVersion === null ? null : parseLoose(config.desktopVersion)
      const p = s.previous
      if (p !== null && p !== current && !isBad(s, p) && parseVersion(p) !== null && (desktop === null || !olderThan(p, desktop))) {
        const dir = versionDir(app, p)
        if (dir !== null && (yield* isComplete(dir))) return { exe: `${dir}/huntaway`, version: p }
      }
      if (config.bundledServer === null) return null
      const ok = yield* fs.stat(config.bundledServer).pipe(
        Effect.map((i) => i.type === "File"),
        Effect.orElseSucceed(() => false),
      )
      return ok ? { exe: config.bundledServer, version: null } : null
    })

    const rollback = Effect.gen(function* () {
      if (repo === null) return yield* off
      const current = yield* fromApp
      if (current === null)
        return yield* new Unavailable({ what: "rollback", reason: "this server isn't an installed release, so there's nothing to roll back" })
      if ((yield* rollbackTarget) === null) return yield* new Unavailable({ what: "rollback", reason: "there's no earlier version to roll back to" })
      return yield* restarts.begin(
        Effect.gen(function* () {
          const target = yield* rollbackTarget
          if (target === null) return yield* jobFail("there's no earlier version to roll back to")
          yield* restarts.log(`Rolling back from ${current} to ${target.version ?? "the server this host was installed as"}`)
          yield* beforeSwitch(target.version ?? config.desktopVersion?.trim().replace(/^v+/, "") ?? null)
          const [old] = yield* change((s) => rolledBack(s, current, target.version))
          const failed = yield* Effect.flip(restarts.restartInto(target.exe))
          yield* change((s) => notRolledBack(s, old, current, target.version))
          return yield* failed
        }),
      )
    }).pipe(Effect.withSpan("Releases.rollback"))

    const settle = Effect.gen(function* () {
      const v = yield* fromApp
      if (v === null) {
        if (repo === null) return null
        const [old, next] = yield* change((s) => superseded(s, running))
        if (!sameInstalled(old, next))
          yield* Effect.logInfo(`this server (${config.version}) is newer than the releases installed in app/ before it; forgetting them`)
        return null
      }
      const [, next] = yield* change((s) => settled(s, v))
      yield* Effect.logInfo(`running release ${v} (previous ${next.previous ?? "none"})`)
      const typed = yield* Effect.forEach(
        yield* readAppEntries,
        (name) =>
          fs.stat(`${app}/${name}`).pipe(
            Effect.map((i) => ({ name, dir: i.type === "Directory" })),
            Effect.orElseSucceed(() => ({ name, dir: false })),
          ),
        { concurrency: 1 },
      )
      yield* Effect.forEach(toPrune(typed, next), (name) => Effect.andThen(Effect.logInfo(`removing ${app}/${name}`), removeDir(`${app}/${name}`)), {
        concurrency: 1,
        discard: true,
      })
      return v
    }).pipe(
      Effect.catch((e) => Effect.logWarning(`settling the release this server runs: ${e.reason}`).pipe(Effect.as(null))),
      Effect.withSpan("Releases.settle"),
    )

    const status: Effect.Effect<ReleaseStatus | null> = Effect.gen(function* () {
      if (repo === null) return null
      const s = yield* read
      const l = last.latest
      const target = yield* rollbackTarget
      return {
        repo,
        running: config.version,
        exe,
        latest:
          l === null
            ? null
            : {
                version: versionString(l.version),
                prerelease: l.release.prerelease === true,
                published_at: l.release.published_at ?? null,
                notes: l.release.body ?? null,
                url: l.release.html_url ?? "",
                asset: assetJson(l.asset),
                newer: compare(l.version, running) > 0,
              },
        prereleases: yield* prereleases,
        checked_at: last.checkedAt,
        error: last.error,
        rate_limit_reset: last.rateLimitReset,
        shell: shellStatus({ version: config.desktopVersion, shell: config.desktopShell, install: config.desktopInstall, platform: config.platform }, l),
        bundled_server: config.bundledServer,
        staged: yield* stagedOf(s),
        download: reported((yield* SubscriptionRef.get(download)).d),
        previous: s.previous,
        bad: s.bad,
        rollback_to: target === null ? null : (target.version ?? "bundled"),
      }
    })

    if (repo !== null) {
      yield* Effect.logInfo(`checking ${repo}'s GitHub releases for updates`)
      yield* check.pipe(Effect.delay("30 seconds"), Effect.andThen(check.pipe(Effect.repeat(Schedule.spaced("6 hours")))), Effect.forkScoped)
      const watch = yield* events.watch(undefined)
      let seenPre = (yield* settings.get).release_prereleases
      yield* watch.live.pipe(
        Stream.runForEach((e) => {
          if (e.type !== "settings_changed" || seenPre === e.settings.release_prereleases) return Effect.void
          seenPre = e.settings.release_prereleases
          return Effect.asVoid(FiberSet.run(background, check))
        }),
        Effect.forkScoped,
      )
    }

    return { status, check: repo === null ? Effect.fail(off) : check, update, updateFromHub, rollback, settle }
  }).pipe(Effect.annotateLogs({ module: "release" })),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly execInstalled = Layer.effectDiscard(
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const supervisor = yield* Supervisor
      if (config.releaseRepo === null || config.desktopVersion !== null || supervisor.pid === null || config.exe === null) return
      const app = (yield* DataDir).file("app")
      if ((yield* runningFromApp(app, config.exe)) !== null) return
      const running = parseVersion(config.version)
      if (running === null) return
      const old = yield* readInstalled(app)
      const candidates = [old.current, old.previous, old.trying]
      const done = yield* Effect.forEach(candidates, (c) => (c === null ? Effect.succeed(false) : complete(`${app}/${c}`)), { concurrency: 1 })
      const ok = new Set(candidates.filter((v, i): v is string => v !== null && done[i] === true))
      const { next, pick: chosen, failed } = chooseAtStartup(old, running, (v) => ok.has(v) && versionDir(app, v) !== null)
      if (failed !== null) yield* Effect.logWarning(`release ${failed} didn't start last time, so it isn't started or offered again`)
      if (!sameInstalled(next, old)) yield* writeInstalled(app, next)
      if (chosen === null) return
      const bin = `${app}/${chosen}/huntaway`
      yield* Effect.logInfo(`starting release ${chosen}, which this host last updated to, from ${bin}`)
      const failure = yield* Effect.flip(supervisor.exec(bin, config.args, config.bundledServer === null ? [["HUNTAWAY_BUNDLED_SERVER", config.exe]] : []))
      yield* Effect.logWarning(`starting ${bin}: ${failure.message}; running ${config.version} instead`)
      const s = yield* readInstalled(app)
      if (s.trying === chosen) yield* writeInstalled(app, { ...s, trying: null, bad: isBad(s, chosen) ? s.bad : [...s.bad, chosen] })
    }).pipe(
      Effect.catch((e) => Effect.logWarning(`choosing a release in app/ to start: ${e.message}`)),
      Effect.annotateLogs({ module: "release" }),
    ),
  )
}
