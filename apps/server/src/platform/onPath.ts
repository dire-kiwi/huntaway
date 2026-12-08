import { Effect } from "effect"
import type { FileSystem } from "effect"

/** Whether a program is there: a path that exists, or a name in one of `path`'s folders (the old `on_path`). */
export const onPath = (fs: FileSystem.FileSystem, path: string, program: string): Effect.Effect<boolean> => {
  const places = program.includes("/") ? [program] : path.split(":").flatMap((d) => (d === "" ? [] : [`${d}/${program}`]))
  return Effect.map(
    Effect.forEach(places, (p) => fs.exists(p).pipe(Effect.orElseSucceed(() => false)), { concurrency: 1 }),
    (found) => found.some((x) => x),
  )
}
