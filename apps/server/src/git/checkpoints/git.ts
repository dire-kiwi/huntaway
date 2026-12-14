import type { FileSystem } from "effect"
import { Effect, Option } from "effect"
import type { GitBytes, GitFailed, GitShape } from "../Git.ts"
import { clearLocation } from "../Git.ts"
import { lines } from "../paths.ts"
import { CheckpointFailed, MAX_UNTRACKED, MAX_UNTRACKED_FILE } from "./model.ts"
import type { Checkpoint, Snap } from "./model.ts"

export interface Tools {
  readonly run: (dir: string, args: ReadonlyArray<string>, options?: RunOptions) => Effect.Effect<GitBytes, GitFailed>
  readonly ok: (dir: string, args: ReadonlyArray<string>, options?: RunOptions) => Effect.Effect<Uint8Array, CheckpointFailed>
  readonly fs: FileSystem.FileSystem
  readonly uuid: Effect.Effect<string>
}

export interface RunOptions {
  readonly env?: Readonly<Record<string, string>>
  readonly stdin?: string | Uint8Array
}

export const tools = (git: GitShape, fs: FileSystem.FileSystem, uuid: Effect.Effect<string>): Tools => {
  const run = (dir: string, args: ReadonlyArray<string>, options: RunOptions = {}) =>
    git.bytes(dir, args, {
      env: { ...clearLocation, ...options.env },
      noLocks: true,
      timeout: "10 minutes",
      ...(options.stdin === undefined ? {} : { stdin: options.stdin }),
    })
  const ok = (dir: string, args: ReadonlyArray<string>, options?: RunOptions) =>
    run(dir, args, options).pipe(
      Effect.mapError((e) => new CheckpointFailed({ reason: `git ${args[0] ?? ""} failed: ${e.reason}` })),
      Effect.flatMap((out) =>
        out.ok ? Effect.succeed(out.stdout) : Effect.fail(new CheckpointFailed({ reason: `git ${args[0] ?? ""} failed: ${out.stderr.trim()}` })),
      ),
    )
  return { run, ok, fs, uuid }
}

const utf8 = new TextDecoder()
const strictUtf8 = new TextDecoder("utf-8", { fatal: true })

export const byteString = (bytes: Uint8Array): string => {
  let out = ""
  for (let i = 0; i < bytes.length; i += 8192) out += String.fromCharCode(...bytes.subarray(i, i + 8192))
  return out
}

export const bytesOf = (s: string): Uint8Array => Uint8Array.from(s, (c) => c.charCodeAt(0) & 0xff)
export const text = (bytes: Uint8Array): string => utf8.decode(bytes).trim()
export const splitNul = (bytes: Uint8Array): Array<string> =>
  byteString(bytes)
    .split("\0")
    .filter((p) => p !== "")
export const lossy = (p: string): string => utf8.decode(bytesOf(p))

export const fsPath = (top: string, rel: string): string | null => {
  try {
    return `${top}/${strictUtf8.decode(bytesOf(rel))}`
  } catch {
    return null
  }
}

export const nulList = (paths: Iterable<string>): Uint8Array => {
  let s = ""
  for (const p of paths) s += `${p}\0`
  return bytesOf(s)
}

export const outputLines = (bytes: Uint8Array): Array<string> => lines(utf8.decode(bytes))

const dirname = (p: string): string => {
  const i = p.lastIndexOf("/")
  return i <= 0 ? "/" : p.slice(0, i)
}

const fsFailed = (what: string) => (e: { readonly message: string }) => new CheckpointFailed({ reason: `${what}: ${e.message}` })

export const withScratchIndex = <A, E>(
  t: Tools,
  top: string,
  copy: boolean,
  use: (env: Readonly<Record<string, string>>) => Effect.Effect<A, E>,
): Effect.Effect<A, E | CheckpointFailed> =>
  Effect.acquireUseRelease(
    Effect.gen(function* () {
      const index = text(yield* t.ok(top, ["rev-parse", "--path-format=absolute", "--git-path", "index"]))
      const scratch = `${dirname(index)}/huntaway-checkpoint-${yield* t.uuid}.index`
      if (copy && (yield* t.fs.exists(index).pipe(Effect.orElseSucceed(() => false)))) {
        // Keep the original index mtime (to the second) so git doesn't skip same-second same-size edits.
        const info = yield* t.fs.stat(index).pipe(Effect.mapError(fsFailed("reading the worktree's index")))
        const seconds = Math.floor(
          Option.getOrElse(
            Option.map(info.mtime, (d) => d.getTime()),
            () => 0,
          ) / 1000,
        )
        yield* t.fs.copyFile(index, scratch).pipe(Effect.mapError(fsFailed("copying the worktree's index")))
        yield* t.fs.utimes(scratch, seconds, seconds).pipe(Effect.mapError(fsFailed("copying the worktree's index")))
      }
      return scratch
    }),
    (scratch) => use({ GIT_INDEX_FILE: scratch }),
    (scratch) => Effect.andThen(t.fs.remove(scratch, { force: true }).pipe(Effect.ignore), t.fs.remove(`${scratch}.lock`, { force: true }).pipe(Effect.ignore)),
  )

const IDENTITY = {
  GIT_AUTHOR_NAME: "Huntaway",
  GIT_AUTHOR_EMAIL: "huntaway@localhost",
  GIT_COMMITTER_NAME: "Huntaway",
  GIT_COMMITTER_EMAIL: "huntaway@localhost",
}

export const head = (t: Tools, top: string): Effect.Effect<string | null> =>
  t.run(top, ["rev-parse", "-q", "--verify", "HEAD^{commit}"]).pipe(
    Effect.map((o) => (o.ok && text(o.stdout) !== "" ? text(o.stdout) : null)),
    Effect.orElseSucceed(() => null),
  )

export const snapshot = Effect.fnUntraced(function* (t: Tools, top: string, last: Checkpoint | null) {
  const h = yield* head(t, top)
  const tree = yield* withScratchIndex(t, top, true, (env) =>
    Effect.gen(function* () {
      const untracked = splitNul(yield* t.ok(top, ["ls-files", "-z", "--others", "--exclude-standard"], { env }))
      if (untracked.length > MAX_UNTRACKED) {
        return yield* new CheckpointFailed({
          reason: `the worktree has ${untracked.length} untracked files, too many to take a checkpoint of (should some be ignored?)`,
        })
      }
      let spec = ".\0"
      for (const p of untracked) {
        const path = fsPath(top, p)
        const info = path === null ? null : Option.getOrNull(yield* Effect.option(t.fs.lstat(path)))
        if (info !== null && info.type === "File" && Number(info.size) > MAX_UNTRACKED_FILE) spec += `:(exclude,literal)${p}\0`
      }
      const added = yield* t
        .run(top, ["-c", "core.splitIndex=false", "add", "-A", "--ignore-errors", "--pathspec-from-file=-", "--pathspec-file-nul"], {
          env,
          stdin: bytesOf(spec),
        })
        .pipe(Effect.mapError((e) => new CheckpointFailed({ reason: `git add failed: ${e.reason}` })))
      if (!added.ok) yield* Effect.logWarning(`git add for a checkpoint in ${top}: ${added.stderr.trim()}`)
      return text(yield* t.ok(top, ["write-tree"], { env }))
    }),
  )
  if (last !== null && last.tree === tree && last.head === h) return { sha: last.sha, tree, head: h } satisfies Snap
  const sha = text(yield* t.ok(top, ["commit-tree", "--no-gpg-sign", "-m", "Huntaway checkpoint", ...(h === null ? [] : ["-p", h]), tree], { env: IDENTITY }))
  return { sha, tree, head: h } satisfies Snap
})
