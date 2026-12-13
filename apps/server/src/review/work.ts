import { Effect } from "effect"
import type { Project, Task } from "@huntaway/contracts"
import type { GitShape } from "../git/Git.ts"
import type { TaskBaseShape } from "../git/TaskBase.ts"

export const revParse = (git: GitShape, dir: string, rev: string): Effect.Effect<string | null> =>
  git.run(dir, ["rev-parse", "--verify", rev]).pipe(
    Effect.map((o) => (o.ok && o.stdout.trim() !== "" ? o.stdout.trim() : null)),
    Effect.orElseSucceed(() => null),
  )

export interface Work {
  readonly base: string | null
  readonly ownStart: boolean
  readonly elsewhere: boolean
}

export const readWork = Effect.fnUntraced(function* (git: GitShape, base: TaskBaseShape, dir: string, task: Task, project: Project, head: string) {
  const scope = yield* base.workScope(dir, task, project)
  let elsewhere = false
  if (scope.ref !== null) {
    const o = yield* git.run(dir, ["merge-base", scope.ref, "HEAD"]).pipe(Effect.orElseSucceed(() => null))
    elsewhere = o !== null && o.ok && o.stdout.trim() === head
  }
  return { base: scope.ref, ownStart: scope.ownStart, elsewhere } satisfies Work
})
