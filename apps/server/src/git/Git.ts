import { Context, Duration, Effect, FileSystem, Layer, Schema, Stream } from "effect"
import type { PlatformError, Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { lines } from "./paths.ts"

export const MAX_GIT_OUTPUT = 64 * 1024 * 1024

export class GitFailed extends Schema.TaggedError<GitFailed, { readonly brand: unique symbol }>()("GitFailed", {
  command: Schema.String,
  reason: Schema.String,
  code: Schema.NullOr(Schema.Int),
}) {}

export interface GitOptions {
  readonly stdin?: string | Uint8Array
  readonly timeout?: Duration.Input
  readonly env?: Readonly<Record<string, string | undefined>>
  readonly noLocks?: boolean
  readonly bare?: boolean
  readonly maxBytes?: number
}

export interface GitOutput {
  readonly code: number
  readonly ok: boolean
  readonly stdout: string
  readonly stderr: string
}

export interface GitBytes {
  readonly code: number
  readonly ok: boolean
  readonly stdout: Uint8Array
  readonly stderr: string
  readonly truncated: boolean
}

export const GIT_LOCATION_VARS = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_NAMESPACE"] as const

export const clearLocation: Readonly<Record<string, undefined>> = Object.fromEntries(GIT_LOCATION_VARS.map((name) => [name, undefined]))

const collect = (stream: Stream.Stream<Uint8Array, PlatformError.PlatformError>, max: number) =>
  stream.pipe(
    Stream.runFold(
      () => ({ chunks: [] as Array<Uint8Array>, size: 0, truncated: false }),
      (acc, chunk) => {
        if (acc.size >= max) return { ...acc, truncated: true }
        const part = chunk.length > max - acc.size ? chunk.subarray(0, max - acc.size) : chunk
        acc.chunks.push(part)
        return { chunks: acc.chunks, size: acc.size + part.length, truncated: acc.truncated || part.length < chunk.length }
      },
    ),
    Effect.map(({ chunks, size, truncated }) => {
      const out = new Uint8Array(size)
      let at = 0
      for (const c of chunks) {
        out.set(c, at)
        at += c.length
      }
      return { bytes: out, truncated }
    }),
  )

const quietly = <A>(effect: Effect.Effect<A, GitFailed>, fallback: A) => effect.pipe(Effect.orElseSucceed(() => fallback))
const decoder = new TextDecoder()
const text = (bytes: Uint8Array) => decoder.decode(bytes)

export class Git extends Context.Service<Git>()("huntaway-server/git/Git", {
  make: Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem

    const bytes = Effect.fn("Git.bytes")(function* (dir: string, args: ReadonlyArray<string>, options: GitOptions = {}): Effect.fn.Return<GitBytes, GitFailed> {
      const argv = options.bare === true ? [...args] : ["-C", dir, ...args]
      const command = ["git", ...args].join(" ").slice(0, 200)
      const timeout = options.timeout ?? "60 seconds"
      const env = { ...config.agentEnv, GIT_TERMINAL_PROMPT: "0", ...(options.noLocks === true ? { GIT_OPTIONAL_LOCKS: "0" } : {}), ...options.env }
      const input =
        options.stdin === undefined ? new Uint8Array(0) : typeof options.stdin === "string" ? new TextEncoder().encode(options.stdin) : options.stdin
      const once: Effect.Effect<GitBytes, PlatformError.PlatformError, Scope.Scope> = Effect.gen(function* () {
        const handle = yield* spawner.spawn(
          ChildProcess.make("git", argv, { ...(options.bare === true ? { cwd: dir } : {}), env, extendEnv: true, stdin: Stream.make(input) }),
        )
        const [stdout, stderr, code] = yield* Effect.all(
          [collect(handle.stdout, options.maxBytes ?? MAX_GIT_OUTPUT), collect(handle.stderr, 1024 * 1024), handle.exitCode],
          { concurrency: 3 },
        )
        const n = Number(code)
        return { code: n, ok: n === 0, stdout: stdout.bytes, stderr: text(stderr.bytes), truncated: stdout.truncated }
      })
      return yield* once.pipe(
        Effect.scoped,
        Effect.mapError((e) => new GitFailed({ command, reason: `failed to run git: ${e.message}`, code: null })),
        Effect.timeoutOrElse({
          duration: timeout,
          orElse: () => Effect.fail(new GitFailed({ command, reason: `timed out after ${Duration.format(Duration.fromInputUnsafe(timeout))}`, code: null })),
        }),
      )
    })

    const run = Effect.fn("Git.run")(function* (dir: string, args: ReadonlyArray<string>, options?: GitOptions): Effect.fn.Return<GitOutput, GitFailed> {
      const out = yield* bytes(dir, args, options)
      return { code: out.code, ok: out.ok, stdout: text(out.stdout), stderr: out.stderr }
    })

    const ok = Effect.fn("Git.ok")(function* (dir: string, args: ReadonlyArray<string>, options?: GitOptions): Effect.fn.Return<string, GitFailed> {
      const out = yield* run(dir, args, options)
      if (!out.ok) return yield* new GitFailed({ command: ["git", ...args].join(" ").slice(0, 200), reason: out.stderr.trim(), code: out.code })
      return out.stdout
    })

    const canonicalize = (path: string) => fs.realPath(path).pipe(Effect.orElseSucceed(() => null))
    const worktreeList = (repo: string) => quietly(ok(repo, ["worktree", "list", "--porcelain"]).pipe(Effect.map(lines)), null)

    return {
      run,
      bytes,
      ok,
      isRepo: (dir: string) =>
        quietly(
          Effect.map(run(dir, ["rev-parse", "--git-dir"]), (o) => o.ok),
          false,
        ),
      currentBranch: (dir: string) =>
        quietly(
          Effect.map(run(dir, ["symbolic-ref", "--short", "HEAD"]), (o) => (o.ok && o.stdout.trim() !== "" ? o.stdout.trim() : null)),
          null,
        ),
      commit: (repo: string, rev: string) =>
        quietly(
          Effect.map(ok(repo, ["rev-parse", "--verify", "--quiet", `${rev}^{commit}`]), (s) => s.trim()),
          null,
        ),
      isAncestor: (repo: string, a: string, b: string) =>
        quietly(
          Effect.map(run(repo, ["merge-base", "--is-ancestor", a, b]), (o) => o.ok),
          false,
        ),
      checkedOutIn: Effect.fnUntraced(function* (repo: string, branchRef: string) {
        const list = yield* worktreeList(repo)
        if (list === null) return null
        let dir: string | null = null
        for (const line of list) {
          if (line.startsWith("worktree ")) dir = line.slice("worktree ".length)
          else if (line.startsWith("branch ") && line.slice("branch ".length) === branchRef) return dir
        }
        return null
      }),
      isWorktreeOf: Effect.fnUntraced(function* (repo: string, dir: string) {
        const list = yield* worktreeList(repo)
        if (list === null) return false
        const d = (yield* canonicalize(dir)) ?? dir
        for (const line of list) {
          if (line.startsWith("worktree ") && (yield* canonicalize(line.slice("worktree ".length))) === d) return true
        }
        return false
      }),
      validBranchName: (name: string) =>
        name.includes("@{")
          ? Effect.succeed(false)
          : quietly(
              Effect.map(run("/", ["check-ref-format", "--branch", name], { bare: true, env: { GIT_DIR: undefined, GIT_WORK_TREE: undefined } }), (o) => o.ok),
              false,
            ),
      canonicalize,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type GitShape = (typeof Git)["Service"]
