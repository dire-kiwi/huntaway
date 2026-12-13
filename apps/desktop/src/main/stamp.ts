import { Effect, FileSystem, Path } from "effect"
import { Digest } from "effect/crypto"

export const FRAME_FILES: ReadonlyArray<string> = ["boot.cjs"]
const encoder = new TextEncoder()

const stampOf = Effect.fn("stamp")(function* (dir: string, files: ReadonlyArray<string>, electronVersion: string | null) {
  const [fs, path, digest] = yield* Effect.all([FileSystem.FileSystem, Path.Path, Digest.Digest], { concurrency: 1 })
  const parts = yield* Effect.forEach(files, (f) => Effect.map(fs.readFile(path.join(dir, f)), (c) => [encoder.encode(f), c]), { concurrency: 1 })
  const chunks = [...parts.flat(), ...(electronVersion === null ? [] : [encoder.encode(electronVersion)])]
  const all = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0))
  let at = 0
  for (const c of chunks) {
    all.set(c, at)
    at += c.length
  }
  return yield* digest.digestHex(Digest.sha256, all)
})

export const shellStamp = Effect.fn("shellStamp")(function* (dir: string, electronVersion: string | null) {
  return yield* stampOf(dir, (yield* (yield* FileSystem.FileSystem).readDirectory(dir)).toSorted(), electronVersion)
})

export const frameStamp = (dir: string, electronVersion: string | null) => stampOf(dir, FRAME_FILES, electronVersion)
