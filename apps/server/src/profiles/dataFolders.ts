import { Effect } from "effect"
import type { FileSystem } from "effect"
import { pathStartsWith } from "./checks.ts"

export const removeUnusedDir = (fs: FileSystem.FileSystem, dir: string, used: ReadonlyArray<string>, what: string): Effect.Effect<void> =>
  Effect.gen(function* () {
    const info = yield* fs.stat(dir).pipe(Effect.option)
    if (info._tag === "None" || info.value.type !== "Directory") return
    const canonical = (p: string) => fs.realPath(p).pipe(Effect.orElseSucceed(() => p))
    const roots = [yield* canonical(dir), dir]
    for (const p of used) {
      if (!p.startsWith("/")) continue
      const real = yield* canonical(p)
      if (roots.some((root) => pathStartsWith(real, root) || pathStartsWith(p, root))) {
        yield* Effect.logWarning(`keeping ${dir} after deleting its ${what}: ${p} is in it`)
        return
      }
    }
    yield* fs.remove(dir, { recursive: true }).pipe(Effect.catch((e) => Effect.logWarning(`removing ${dir} after deleting its ${what}: ${e.message}`)))
  })
