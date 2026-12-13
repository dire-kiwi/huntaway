import { Context, Deferred, Effect, FileSystem, Layer, Ref, Schema } from "effect"
import { Digest } from "effect/crypto"
import { HttpClient } from "effect/http"
import type { DesktopInstall } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Proc } from "../platform/Proc.ts"
import { installVersionedArchive } from "./archiveInstall.ts"
import { CuaDriver } from "./CuaDriver.ts"
import type { CuaRelease } from "./cua.ts"

export class InstallError extends Schema.TaggedError<InstallError, { readonly brand: unique symbol }>()("InstallError", { reason: Schema.String }) {}
const going = (job: DesktopInstall | null): job is DesktopInstall => job !== null && job.phase !== "done" && job.phase !== "failed"

export class CuaInstall extends Context.Service<CuaInstall>()("huntaway-server/desktop/CuaInstall", {
  make: Effect.gen(function* () {
    const driver = yield* CuaDriver
    const fs = yield* FileSystem.FileSystem
    const deps = { fs, proc: yield* Proc, client: yield* HttpClient.HttpClient, digest: yield* Digest.Digest }
    const scope = yield* Effect.scope
    const job = yield* Ref.make<DesktopInstall | null>(null)
    const ended = yield* Ref.make(yield* Deferred.make<void>())
    const root = driver.installRoot
    const progress = (change: Partial<DesktopInstall>) => Ref.update(job, (j): DesktopInstall | null => (j === null ? j : Object.assign({}, j, change)))

    const install = Effect.fn("CuaInstall.install")(function* (release: CuaRelease) {
      yield* installVersionedArchive(deps, {
        root,
        version: release.version,
        url: release.url,
        bytes: release.bytes,
        sha256: release.sha256,
        format: "tar.gz",
        verifyFile: "cua-driver",
        missingFileReason: "the archive has no cua-driver at its top",
        maxBytesReason: `the download is bigger than the release's ${release.bytes} bytes`,
        onPhase: (phase, received) => progress({ phase, received }),
      }).pipe(Effect.mapError((e) => new InstallError({ reason: e.reason })))
    })

    const start = Effect.fn("CuaInstall.start")(function* (release: CuaRelease) {
      const fresh: DesktopInstall = {
        version: release.version,
        phase: "downloading",
        received: 0,
        total: release.bytes,
        error: null,
        started_at: yield* nowTimestamp,
        finished_at: null,
      }
      const [began, current] = yield* Ref.modify(job, (j): readonly [readonly [boolean, DesktopInstall], DesktopInstall | null] =>
        going(j) ? [[false, j], j] : [[true, fresh], fresh],
      )
      if (!began) return current
      const done = yield* Deferred.make<void>()
      yield* Ref.set(ended, done)
      yield* install(release).pipe(
        Effect.andThen(Effect.flatMap(nowTimestamp, (at) => progress({ phase: "done", finished_at: at }))),
        Effect.andThen(driver.stop),
        Effect.catch((e) =>
          Effect.flatMap(nowTimestamp, (at) => progress({ phase: "failed", error: e.reason, finished_at: at })).pipe(
            Effect.andThen(Effect.logError(`installing Cua Driver ${release.version} failed: ${e.reason}`)),
          ),
        ),
        Effect.ensuring(Deferred.succeed(done, undefined)),
        Effect.forkIn(scope),
      )
      return current
    })

    return {
      current: Ref.get(job),
      settled: Effect.gen(function* () {
        if (going(yield* Ref.get(job))) yield* Deferred.await(yield* Ref.get(ended))
        return yield* Ref.get(job)
      }),
      start,
      install,
      uninstall: fs.remove(root, { recursive: true, force: true }).pipe(Effect.ignore, Effect.andThen(Ref.set(job, null))),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
