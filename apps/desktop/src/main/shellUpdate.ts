import { Cause, DateTime, Effect, FileSystem, Layer, Option, Path, Schema, Stream } from "effect"
import type { PlatformError } from "effect"
import { Digest } from "effect/crypto"
import { Headers, HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Rpc, RpcClient, RpcGroup, RpcMiddleware } from "effect/rpc"
import { Auth, RequiredScope, RpcNdjson } from "@huntaway/contracts"
import { compareVersions, packageName } from "../shared/versions.ts"
import type { UpdateKind } from "../shared/versions.ts"

export class ShellUpdateFailed extends Schema.TaggedError<ShellUpdateFailed, { readonly brand: unique symbol }>()("ShellUpdateFailed", {
  message: Schema.String,
}) {}

const fail = (message: string) => Effect.fail(new ShellUpdateFailed({ message }))

export interface Progress {
  readonly phase: "checking" | "downloading" | "installing" | "restarting"
  readonly version?: string
  readonly bytes?: number
  readonly total?: number
}

const AdminStatus = Schema.Struct({
  release: Schema.optionalKey(
    Schema.NullOr(
      Schema.Struct({
        latest: Schema.optionalKey(Schema.NullOr(Schema.Struct({ version: Schema.String }))),
        shell: Schema.optionalKey(Schema.NullOr(Schema.Struct({ outdated: Schema.Boolean }))),
      }),
    ),
  ),
})
export type ReleaseStatus = typeof AdminStatus.Type
export const ShellRpcs = RpcGroup.make(Rpc.make("admin.status", { success: AdminStatus }).annotate(RequiredScope, "admin")).middleware(Auth)

const describe = (error: unknown): string =>
  typeof error === "object" && error !== null && "_tag" in error && typeof error._tag === "string"
    ? "message" in error && typeof error.message === "string" && error.message !== ""
      ? error.message
      : error._tag
    : String(error)

export const shellReleaseOf = (status: ReleaseStatus, current: string): { readonly version: string } | { readonly nothing: string } => {
  const release = status.release ?? null
  const version = release?.latest?.version
  if (release === null || version === undefined) return { nothing: "The server hasn't found a release yet. Check for updates in Settings → Server first." }
  if (release.shell?.outdated !== true) return { nothing: `This app already has v${version}'s shell, so there's nothing to install.` }
  if (current !== "" && !(compareVersions(version, current) > 0))
    return { nothing: `This app (v${current}) isn't older than v${version}, so there's nothing to install.` }
  return { version }
}

export const latestShellRelease = Effect.fn("shellUpdate.latest")(function* (options: {
  readonly base: string
  readonly token: string
  readonly current: string
}) {
  const layer = Layer.mergeAll(
    RpcClient.layerProtocolHttp({ url: `${options.base.replace(/\/+$/, "")}/api/rpc` }).pipe(Layer.provide(RpcNdjson)),
    RpcMiddleware.layerClient(Auth, ({ next, request }) =>
      next({ ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${options.token}`) }),
    ),
  )
  const asking = "Couldn't ask the server which release is the latest"
  const status = yield* Effect.scoped(
    Effect.flatMap(Layer.build(layer), (ctx) =>
      Effect.flatMap(RpcClient.make(ShellRpcs, { flatten: true }).pipe(Effect.provideContext(ctx)), (c) => c("admin.status", undefined)),
    ),
  ).pipe(
    Effect.catchCause((cause) => fail(`${asking}: ${describe(Cause.squash(cause))}`)),
    Effect.timeoutOrElse({ duration: "10 seconds", orElse: () => fail(`${asking}: it didn't answer in time.`) }),
  )
  const found = shellReleaseOf(status, options.current)
  return "version" in found ? found.version : yield* fail(found.nothing)
})

const GitHubRelease = Schema.Struct({
  assets: Schema.optionalKey(
    Schema.Array(
      Schema.Struct({
        name: Schema.String,
        browser_download_url: Schema.String,
        size: Schema.optionalKey(Schema.NullOr(Schema.Finite)),
        digest: Schema.optionalKey(Schema.NullOr(Schema.String)),
      }),
    ),
  ),
})
const GitHubMessage = Schema.Struct({ message: Schema.optionalKey(Schema.String) })
const GITHUB_HEADERS = { accept: "application/vnd.github+json", "x-github-api-version": "2022-11-28", "user-agent": "huntaway-desktop" }

export interface Package {
  readonly name: string
  readonly url: string
  readonly size: number
  readonly sha256: string
}

const refusal = (response: HttpClientResponse.HttpClientResponse, what: string) =>
  Effect.gen(function* () {
    if ((response.status === 403 || response.status === 429) && response.headers["x-ratelimit-remaining"] === "0") {
      const reset = Number(response.headers["x-ratelimit-reset"])
      const at = reset > 0 ? ` until ${DateTime.formatLocal(DateTime.makeUnsafe(reset * 1000), { timeStyle: "medium" })}` : ""
      return yield* fail(`GitHub's rate limit for this address is used up${at}.`)
    }
    const body = yield* HttpClientResponse.schemaBodyJson(GitHubMessage)(response).pipe(Effect.option)
    const msg = Option.match(body, { onNone: () => "", onSome: (b) => b.message ?? "" })
    return yield* fail(`${what}: GitHub answered ${response.status}${msg ? `: ${msg}` : ""}`)
  })

export const findPackage = Effect.fn("shellUpdate.findPackage")(function* (options: {
  readonly api: string
  readonly repo: string
  readonly version: string
  readonly kind: UpdateKind
  readonly platform: string
}) {
  const client = yield* HttpClient.HttpClient
  const { version } = options
  const name = packageName(options.kind, version, options.platform)
  let release: typeof GitHubRelease.Type | null = null
  for (const tag of [`v${version}`, version]) {
    const response = yield* client
      .execute(HttpClientRequest.get(`${options.api}/repos/${options.repo}/releases/tags/${encodeURIComponent(tag)}`, { headers: GITHUB_HEADERS }))
      .pipe(
        Effect.timeoutOrElse({ duration: "30 seconds", orElse: () => fail(`Couldn't reach GitHub for release v${version}: it didn't answer in time.`) }),
        Effect.catchTag("HttpClientError", (e) => fail(`Couldn't reach GitHub for release v${version}: ${e.message}`)),
      )
    if (response.status === 404) continue
    if (response.status < 200 || response.status >= 300) return yield* refusal(response, `Couldn't read release v${version}`)
    release = yield* HttpClientResponse.schemaBodyJson(GitHubRelease)(response).pipe(
      Effect.catch(() => fail(`Couldn't read release v${version}: GitHub's answer isn't a release.`)),
    )
    break
  }
  if (release === null) return yield* fail(`GitHub has no release v${version} in ${options.repo}.`)
  const asset = (release.assets ?? []).find((a) => a.name === name)
  if (asset === undefined) return yield* fail(`Release v${version} has no ${name}.`)
  const sha256 = /^sha256:([0-9a-f]{64})$/i.exec(asset.digest ?? "")?.[1]?.toLowerCase()
  if (sha256 === undefined) return yield* fail(`GitHub gives no sha256 digest for ${name}, so its download can't be checked.`)
  return { name, url: asset.browser_download_url, size: asset.size ?? 0, sha256 } satisfies Package
})

export const download = Effect.fn("shellUpdate.download")(function* (options: {
  readonly url: string
  readonly file: string
  readonly sha256: string
  readonly size?: number
  readonly onProgress?: (bytes: number, total: number) => Effect.Effect<void>
}) {
  const [fs, path, client, digest] = yield* Effect.all([FileSystem.FileSystem, Path.Path, HttpClient.HttpClient, Digest.Digest], { concurrency: 1 })
  const [name, where, report] = [path.basename(options.file), path.dirname(options.file), options.onProgress ?? (() => Effect.void)]
  const cutOff = (why: string) => fail(`The download of ${path.basename(options.url)} was cut off: ${why}`)
  yield* Effect.scoped(
    Effect.gen(function* () {
      const out = yield* fs
        .open(options.file, { flag: "wx", mode: 0o644 })
        .pipe(Effect.catch((e) => fail(`Couldn't save the download in ${where}: ${e.message}`)))
      yield* Effect.gen(function* () {
        const res = yield* client
          .execute(HttpClientRequest.get(options.url, { headers: { "user-agent": "huntaway-desktop" } }))
          .pipe(Effect.catchTag("HttpClientError", (e) => fail(`Couldn't download ${name}: ${e.message}`)))
        if (res.status < 200 || res.status >= 300) return yield* fail(`Couldn't download the package: ${options.url} answered ${res.status}.`)
        const total = Number(res.headers["content-length"]) || (options.size ?? 0)
        let bytes = 0
        yield* report(0, total)
        yield* res.stream.pipe(
          Stream.runForEach((chunk) =>
            out.writeAll(chunk).pipe(
              Effect.catch((e) => fail(`Couldn't save the download in ${where}: ${e.message}`)),
              Effect.andThen(Effect.suspend(() => report((bytes += chunk.length), total))),
            ),
          ),
          Effect.catchTag("HttpClientError", (e) => cutOff(e.message)),
        )
        if (total > 0 && bytes < total) return yield* cutOff(`${bytes} of ${total} bytes.`)
        const got = yield* digest.digestHex(
          Digest.sha256,
          yield* fs.readFile(options.file).pipe(Effect.catch((e) => fail(`Couldn't read the download back: ${e.message}`))),
        )
        if (got !== options.sha256)
          return yield* fail(`The download of ${path.basename(options.url)} doesn't match its sha256 digest (got ${got}, expected ${options.sha256}).`)
        return yield* Effect.void
      }).pipe(
        Effect.timeoutOrElse({ duration: "30 minutes", orElse: () => cutOff("it took more than 30 minutes.") }),
        Effect.tapError(() => fs.remove(options.file, { force: true }).pipe(Effect.ignore)),
      )
    }),
  )
})

export const updateAppImage = Effect.fn("shellUpdate.appImage")(function* (options: {
  readonly appimage: string
  readonly pkg: Package
  readonly onProgress?: (bytes: number, total: number) => Effect.Effect<void>
}) {
  const [fs, path] = yield* Effect.all([FileSystem.FileSystem, Path.Path], { concurrency: 1 })
  const [dir, base, yourself] = [path.dirname(options.appimage), path.basename(options.appimage), "Download the new AppImage and put it in place yourself."]
  yield* fs.access(dir, { writable: true }).pipe(Effect.catch(() => fail(`The app can't replace itself: ${dir} isn't writable by you. ${yourself}`)))
  const stage = yield* fs
    .makeTempDirectory({ directory: dir, prefix: `.${base}.update-` })
    .pipe(Effect.catch((e) => fail(`The app can't replace itself: ${e.message}. ${yourself}`)))
  yield* Effect.gen(function* () {
    const tmp = path.join(stage, base)
    yield* download({ ...options.pkg, file: tmp, ...(options.onProgress ? { onProgress: options.onProgress } : {}) })
    const mode = yield* fs.stat(options.appimage).pipe(
      Effect.map((i) => i.mode & 0o7777),
      Effect.orElseSucceed(() => 0o755),
    )
    yield* fs.chmod(tmp, mode | 0o111).pipe(
      Effect.andThen(fs.rename(tmp, options.appimage)),
      Effect.catch((e) => fail(`The app couldn't replace ${options.appimage}: ${e.message}. ${yourself}`)),
    )
  }).pipe(Effect.ensuring(fs.remove(stage, { recursive: true, force: true }).pipe(Effect.ignore)))
})

const textOf = (stream: Stream.Stream<Uint8Array, PlatformError.PlatformError>) => stream.pipe(Stream.decodeText(), Stream.mkString)
const tail = (text: string, lines = 6) => text.trim().split("\n").slice(-lines).join("\n")

export const updatePacman = Effect.fn("shellUpdate.pacman")(function* (options: {
  readonly pkg: Package
  readonly tmpdir: string
  readonly pkexec?: string
  readonly onProgress?: (bytes: number, total: number) => Effect.Effect<void>
  readonly onInstalling?: Effect.Effect<void>
}) {
  const [fs, path, spawner] = yield* Effect.all([FileSystem.FileSystem, Path.Path, ChildProcessSpawner.ChildProcessSpawner], { concurrency: 1 })
  const instead = "Install it with the sudo pacman command instead."
  const dir = yield* fs
    .makeTempDirectory({ directory: options.tmpdir, prefix: "huntaway-update-" })
    .pipe(Effect.catch((e) => fail(`Couldn't make a folder for the download: ${e.message}`)))
  yield* Effect.gen(function* () {
    const file = path.join(dir, options.pkg.name)
    yield* download({ ...options.pkg, file, ...(options.onProgress ? { onProgress: options.onProgress } : {}) })
    yield* options.onInstalling ?? Effect.void
    const ran = yield* Effect.scoped(
      Effect.flatMap(spawner.spawn(ChildProcess.make(options.pkexec ?? "pkexec", ["pacman", "-U", "--noconfirm", file], { stdin: "ignore" })), (h) =>
        Effect.map(Effect.all([textOf(h.stdout), textOf(h.stderr), h.exitCode], { concurrency: 3 }), ([out, err, code]) => ({
          code: Number(code),
          output: out + err,
        })),
      ),
    ).pipe(Effect.result)
    if (ran._tag === "Failure") {
      const e = ran.failure
      if (e._tag === "PlatformError" && e.reason._tag === "NotFound")
        return yield* fail(`pkexec isn't installed, so the app can't ask for the password to install the package. ${instead}`)
      return yield* fail(`Couldn't run pkexec: ${describe(e)}. ${instead}`)
    }
    const { code, output } = ran.success
    if (code === 126) return yield* fail(`The password prompt was cancelled, so nothing was installed. ${instead}`)
    if (code === 127) {
      const why = /authentication agent/i.test(output)
        ? "there's no polkit agent running to ask for the password"
        : `pkexec couldn't ask for the password${output.trim() === "" ? "" : ` (${tail(output, 2)})`}`
      return yield* fail(`The package wasn't installed: ${why}. ${instead}`)
    }
    if (code !== 0) return yield* fail(`pacman couldn't install the package (exit ${code})${output.trim() === "" ? "." : `:\n${tail(output)}`}`)
    return yield* Effect.void
  }).pipe(Effect.ensuring(fs.remove(dir, { recursive: true, force: true }).pipe(Effect.ignore)))
})

export const updateShell = Effect.fn("shellUpdate")(function* (options: {
  readonly kind: UpdateKind
  readonly appimage: string | null
  readonly base: string
  readonly token: string
  readonly current: string
  readonly api: string
  readonly repo: string
  readonly platform: string
  readonly tmpdir: string
  readonly pkexec?: string
  readonly onProgress: (progress: Progress) => Effect.Effect<void>
}) {
  yield* options.onProgress({ phase: "checking" })
  const version = yield* latestShellRelease(options)
  const pkg = yield* findPackage({ api: options.api, repo: options.repo, version, kind: options.kind, platform: options.platform })
  const downloading = (bytes: number, total: number) => options.onProgress({ phase: "downloading", version, bytes, total })
  if (options.kind === "appimage") {
    if (options.appimage === null) return yield* fail("This app isn't running as an AppImage.")
    yield* updateAppImage({ appimage: options.appimage, pkg, onProgress: downloading })
  } else {
    yield* updatePacman({
      pkg,
      tmpdir: options.tmpdir,
      onProgress: downloading,
      onInstalling: options.onProgress({ phase: "installing", version }),
      ...(options.pkexec === undefined ? {} : { pkexec: options.pkexec }),
    })
  }
  return version
})
