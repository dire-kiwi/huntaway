import { Effect, Schema } from "effect"
import type { GitFailed } from "../Git.ts"

export class WorktreeFailed extends Schema.TaggedError<WorktreeFailed, { readonly brand: unique symbol }>()("WorktreeFailed", {
  reason: Schema.String,
}) {
  override get message(): string {
    return this.reason
  }
}

export const fail = (reason: string) => Effect.fail(new WorktreeFailed({ reason }))
export const fromGit = (e: GitFailed) => new WorktreeFailed({ reason: e.code === null ? `${e.command}: ${e.reason}` : `${e.command} failed: ${e.reason}` })

export const within =
  (what: string) =>
  <A, R>(effect: Effect.Effect<A, WorktreeFailed | GitFailed, R>): Effect.Effect<A, WorktreeFailed, R> =>
    effect.pipe(Effect.mapError((e) => new WorktreeFailed({ reason: `${what}: ${e._tag === "GitFailed" ? fromGit(e).reason : e.reason}` })))

export const orFail = <A, R>(effect: Effect.Effect<A, WorktreeFailed | GitFailed, R>): Effect.Effect<A, WorktreeFailed, R> =>
  effect.pipe(Effect.mapError((e) => (e._tag === "GitFailed" ? fromGit(e) : e)))
