import { Clock, Effect, Ref, Schema, Sink, Stream } from "effect"
import type { Context, Duration, FileSystem } from "effect"
import { Digest } from "effect/crypto"
import { HttpClientRequest } from "effect/http"
import type { HttpClient } from "effect/http"
import type { Proc } from "../platform/Proc.ts"
import { unsafeArchivePath } from "./cua.ts"

export class ArchiveError extends Schema.TaggedError<ArchiveError, { readonly brand: unique symbol }>()("ArchiveError", {
  reason: Schema.String,
}) {}

const fail = (reason: string) => Effect.fail(new ArchiveError({ reason }))
const mapMsg = (prefix: string) => (e: { readonly message: string }) => new ArchiveError({ reason: `${prefix}: ${e.message}` })

export interface DownloadDeps {
  readonly fs: FileSystem.FileSystem
  readonly client: HttpClient.HttpClient
  readonly digest: Context.Service.Shape<typeof Digest.Digest>
}

export interface DownloadOpts {
  readonly url: string
  readonly to: string
  readonly headers?: Record<string, string>
  readonly stallTimeout?: Duration.Input
  readonly maxBytes?: number
  readonly maxBytesReason?: string
  readonly fallbackTotal?: number | null
  readonly checkContentLength?: boolean
  readonly onTotal?: (total: number | null) => Effect.Effect<void>
  readonly onProgress?: (received: number) => Effect.Effect<void>
  readonly httpError?: (status: number) => string
}

export const downloadArchive = (deps: DownloadDeps, opts: DownloadOpts) =>
  Effect.gen(function* () {
    const req = HttpClientRequest.get(opts.url, opts.headers ? { headers: opts.headers } : undefined)
    let resEff = deps.client.execute(req).pipe(Effect.mapError((e) => new ArchiveError({ reason: `downloading ${opts.url}: ${e.message}` })))
    if (opts.stallTimeout !== undefined) {
      resEff = resEff.pipe(Effect.timeoutOrElse({ duration: opts.stallTimeout, orElse: () => fail("no answer") }))
    }
    const res = yield* resEff
    if (res.status < 200 || res.status >= 300) {
      return yield* fail(opts.httpError ? opts.httpError(res.status) : `downloading ${opts.url}: HTTP ${res.status}`)
    }
    const lenHdr = res.headers["content-length"]
    const total = lenHdr !== undefined && /^\d+$/.test(lenHdr) ? Number(lenHdr) : (opts.fallbackTotal ?? null)
    if (opts.onTotal) yield* opts.onTotal(total)
    const bytes = yield* Ref.make(0)
    let stream = res.stream.pipe(Stream.mapError((e) => new ArchiveError({ reason: `downloading ${opts.url}: ${e.message}` })))
    if (opts.stallTimeout !== undefined) {
      stream = stream.pipe(
        Stream.catch(() => Stream.fromEffect(Effect.flatMap(Ref.get(bytes), (n) => fail(`it was cut off at ${n} bytes`)))),
        Stream.timeoutOrElse({
          duration: opts.stallTimeout,
          orElse: () => Stream.fromEffect(Effect.flatMap(Ref.get(bytes), (n) => fail(`it stalled at ${n} bytes`))),
        }),
      )
    }
    yield* stream.pipe(
      Stream.tap((chunk) =>
        Effect.gen(function* () {
          const n = yield* Ref.updateAndGet(bytes, (b) => b + chunk.byteLength)
          if (opts.maxBytes !== undefined && n > opts.maxBytes) {
            return yield* fail(opts.maxBytesReason ?? `the download is bigger than ${opts.maxBytes} bytes`)
          }
          if (opts.onProgress) yield* opts.onProgress(n)
          return yield* Effect.void
        }),
      ),
      Stream.run(deps.fs.sink(opts.to).pipe(Sink.mapError(mapMsg("saving the download")))),
    )
    const received = yield* Ref.get(bytes)
    if (opts.checkContentLength && total !== null && total !== received) {
      return yield* fail(`it was cut off at ${received} of ${total} bytes`)
    }
    const data = yield* deps.fs.readFile(opts.to).pipe(Effect.mapError(mapMsg("reading the download")))
    const sha256 = yield* deps.digest.digestHex(Digest.sha256, data)
    return { received, sha256 }
  })

export interface UnpackOpts {
  readonly archive: string
  readonly destDir: string
  readonly format: "tar.gz" | "zip"
  readonly stripComponents?: number
  readonly timeout?: Duration.Input
  readonly checkList?: (stdout: string) => string | null | undefined
  readonly checkVerbose?: (stdout: string) => string | null | undefined
  readonly onBeforeExtract?: Effect.Effect<void>
}

export const unpackArchive = (deps: { readonly fs: FileSystem.FileSystem; readonly proc: Context.Service.Shape<typeof Proc> }, opts: UnpackOpts) =>
  Effect.gen(function* () {
    const run = (cmd: string, args: ReadonlyArray<string>, what: string) =>
      deps.proc.run(cmd, args, opts.timeout ? { timeout: opts.timeout } : undefined).pipe(
        Effect.mapError((e) => new ArchiveError({ reason: `${what}: ${e.reason}` })),
        Effect.flatMap((r) => (r.code === 0 ? Effect.succeed(r.stdout) : fail(`${what}: ${r.stderr.trim()}`))),
      )
    const listCmd: readonly [string, ReadonlyArray<string>, string] =
      opts.format === "zip"
        ? ["unzip", ["-Z1", opts.archive], "reading the archive (is unzip installed?)"]
        : ["tar", ["-tzf", opts.archive], "reading the archive"]
    const listOut = yield* run(listCmd[0], listCmd[1], listCmd[2])
    const checkList =
      opts.checkList ??
      ((out) => {
        const bad = unsafeArchivePath(out)
        return bad === undefined ? null : `the archive has an unsafe path: ${bad}`
      })
    const bad = checkList(listOut)
    if (bad !== null && bad !== undefined) return yield* fail(bad)
    if (opts.checkVerbose && opts.format === "tar.gz") {
      const verboseOut = yield* run("tar", ["-tvzf", opts.archive], "reading the archive")
      const vbad = opts.checkVerbose(verboseOut)
      if (vbad !== null && vbad !== undefined) return yield* fail(vbad)
    }
    if (opts.onBeforeExtract) yield* opts.onBeforeExtract
    yield* deps.fs.makeDirectory(opts.destDir, { recursive: true }).pipe(Effect.mapError(mapMsg("unpacking the archive")))
    if (opts.format === "zip") {
      yield* run("unzip", ["-q", opts.archive, "-d", opts.destDir], "unpacking the archive")
    } else {
      const args = [
        "-xzf",
        opts.archive,
        "-C",
        opts.destDir,
        ...(opts.stripComponents ? [`--strip-components=${opts.stripComponents}`] : []),
        "--no-same-owner",
      ]
      yield* run("tar", args, "unpacking the archive")
    }
    return yield* Effect.void
  })

export const pruneVersions = (fs: FileSystem.FileSystem, root: string, keep: string) =>
  Effect.gen(function* () {
    for (const v of yield* fs.readDirectory(root).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))) {
      if (v !== keep && !v.startsWith(".")) yield* fs.remove(`${root}/${v}`, { recursive: true, force: true }).pipe(Effect.ignore)
    }
  })

export interface VersionedInstallOpts {
  readonly root: string
  readonly version: string
  readonly url: string
  readonly bytes: number
  readonly sha256: string
  readonly format: "tar.gz" | "zip"
  readonly verifyFile: string
  readonly missingFileReason: string
  readonly maxBytesReason: string
  readonly onPhase?: (phase: "downloading" | "verifying" | "unpacking", received: number) => Effect.Effect<void>
  readonly onCleanup?: Effect.Effect<void>
}

export const installVersionedArchive = (deps: DownloadDeps & { readonly proc: Context.Service.Shape<typeof Proc> }, opts: VersionedInstallOpts) =>
  Effect.gen(function* () {
    const dest = `${opts.root}/${opts.version}`
    const work = `${opts.root}/.install-${opts.version}-${process.pid}-${yield* Clock.currentTimeMillis}`
    yield* deps.fs.makeDirectory(work, { recursive: true }).pipe(Effect.mapError(mapMsg("making the install's folder")))
    yield* Effect.gen(function* () {
      const archive = `${work}/archive.${opts.format}`
      const onPhase = opts.onPhase
      if (onPhase) yield* onPhase("downloading", 0)
      const { received, sha256 } = yield* downloadArchive(deps, {
        url: opts.url,
        to: archive,
        maxBytes: opts.bytes,
        maxBytesReason: opts.maxBytesReason,
        ...(onPhase ? { onProgress: (n) => onPhase("downloading", n) } : {}),
      })
      if (onPhase) yield* onPhase("verifying", received)
      if (received !== opts.bytes) return yield* fail(`downloaded ${received} bytes, not ${opts.bytes}`)
      if (sha256 !== opts.sha256) return yield* fail(`the download's SHA-256 is ${sha256}, not ${opts.sha256}`)
      if (onPhase) yield* onPhase("unpacking", received)
      const files = `${work}/files`
      yield* unpackArchive(deps, { archive, destDir: files, format: opts.format })
      const exe = yield* deps.fs.stat(`${files}/${opts.verifyFile}`).pipe(Effect.option)
      if (exe._tag === "None" || exe.value.type !== "File") return yield* fail(opts.missingFileReason)
      yield* deps.fs.remove(dest, { recursive: true, force: true }).pipe(Effect.mapError(mapMsg("removing the old copy")))
      return yield* deps.fs.rename(files, dest).pipe(Effect.mapError(mapMsg("putting the install in place")))
    }).pipe(
      Effect.ensuring(deps.fs.remove(work, { recursive: true, force: true }).pipe(Effect.ignore, opts.onCleanup ? Effect.andThen(opts.onCleanup) : (e) => e)),
    )
    yield* pruneVersions(deps.fs, opts.root, opts.version)
    return dest
  })
