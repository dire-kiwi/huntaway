import { Clock, Context, Deferred, Effect, FileSystem, Layer, Schema } from "effect"
import { Digest } from "effect/crypto"
import { HttpClient } from "effect/http"
import { installVersionedArchive } from "../desktop/archiveInstall.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { ChromeReleaseConfig } from "../platform/ServerConfig.ts"

export class ChromeUnavailable extends Schema.TaggedError<ChromeUnavailable, { readonly brand: unique symbol }>()("ChromeUnavailable", {
  reason: Schema.String,
}) {}

export const CHROME_VERSION = "157.0.8103.78"
const ARCHIVES: Readonly<Record<string, readonly [string, number, string]>> = {
  "linux-x64": ["linux64", 127_965_683, "f90329720fb61e5a76da9b6b509b6ad12a484c9c5df0359403e935177c6d153a"],
  "linux-arm64": ["linux-arm64", 128_047_138, "912fbf877e53de34d7b3cca5104f3b95607d41bd35412ccc6cd2a599ff0c0dbf"],
  "mac-arm64": ["mac-arm64", 104_822_985, "17bf66d53c1b1104dcb641c5b331cd4ac5d200c778f5feed0934a0b92deaf8d6"],
  "mac-x64": ["mac-x64", 110_132_547, "f1a6a9561eaf1f409849538de663695d36d72fbf1ebca4d42e47c7b5f2a157f3"],
}

export const pinnedRelease = (platform: string): ChromeReleaseConfig | null => {
  const a = ARCHIVES[platform]
  return a === undefined
    ? null
    : {
        version: CHROME_VERSION,
        url: `https://storage.googleapis.com/chrome-for-testing-public/${CHROME_VERSION}/${a[0]}/chrome-headless-shell-${a[0]}.zip`,
        bytes: a[1],
        sha256: a[2],
        program: `chrome-headless-shell-${a[0]}/chrome-headless-shell`,
      }
}

export type ChromeInstalling = { readonly phase: "downloading" | "verifying" | "unpacking"; readonly received: number; readonly total: number }
const fail = (reason: string) => Effect.fail(new ChromeUnavailable({ reason }))

export class ChromeInstall extends Context.Service<ChromeInstall>()("huntaway-server/browser/ChromeInstall", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const deps = { fs, proc: yield* Proc, client: yield* HttpClient.HttpClient, digest: yield* Digest.Digest }
    const root = `${config.dataDir}/browser/chrome`
    const release = config.chromeRelease ?? pinnedRelease(config.platform)
    let progress: ChromeInstalling | null = null
    let going: Deferred.Deferred<string, ChromeUnavailable> | null = null
    let failed: { readonly at: number; readonly reason: string } | null = null

    const installed = Effect.gen(function* () {
      if (release === null) return yield* fail(`Chrome for Testing has no headless Chrome for ${config.platform}: set HUNTAWAY_CHROME to a Chrome or Chromium.`)
      const path = `${root}/${release.version}/${release.program}`
      if (yield* fs.exists(path).pipe(Effect.orElseSucceed(() => false))) return path
      const now = yield* Clock.currentTimeMillis
      if (failed !== null && now - failed.at < 300_000) return yield* fail(`${failed.reason} (It's tried again five minutes after it failed.)`)
      if (going !== null) return yield* Deferred.await(going)
      const mine = yield* Deferred.make<string, ChromeUnavailable>()
      going = mine
      return yield* installVersionedArchive(deps, {
        root,
        version: release.version,
        url: release.url,
        bytes: release.bytes,
        sha256: release.sha256,
        format: "zip",
        verifyFile: release.program,
        missingFileReason: `the archive has no ${release.program}`,
        maxBytesReason: `the download is bigger than Chrome's ${release.bytes} bytes`,
        onPhase: (phase, received) => Effect.sync(() => void (progress = { phase, received, total: release.bytes })),
        onCleanup: Effect.sync(() => void (progress = null)),
      }).pipe(
        Effect.map((dest) => `${dest}/${release.program}`),
        Effect.mapError((e) => new ChromeUnavailable({ reason: e.reason })),
        Effect.onExit((exit) =>
          Effect.andThen(
            Deferred.done(mine, exit),
            Effect.sync(() => void (going = null)),
          ),
        ),
        Effect.tapError((e) =>
          Effect.andThen(
            Effect.sync(() => void (failed = { at: now, reason: e.reason })),
            Effect.logError(`installing Chrome ${release.version} failed: ${e.reason}`),
          ),
        ),
        Effect.tap(() => Effect.sync(() => void (failed = null))),
      )
    })

    return {
      executable: config.chromeBin === null ? installed : Effect.succeed(config.chromeBin),
      installing: Effect.sync(() => progress),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
