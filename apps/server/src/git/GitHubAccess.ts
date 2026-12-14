import { Context, Effect, Layer, Schema } from "effect"
import type { Task, TaskId } from "@huntaway/contracts"

export class GitHubUnavailable extends Schema.TaggedError<GitHubUnavailable, { readonly brand: unique symbol }>()("GitHubUnavailable", {
  reason: Schema.String,
}) {}

export const PullRequestView = Schema.Struct({
  state: Schema.String,
  headRefName: Schema.String,
  baseRefName: Schema.String,
  headRefOid: Schema.String,
  isCrossRepository: Schema.Boolean,
  url: Schema.String,
})
export type PullRequestView = typeof PullRequestView.Type

export type GitHubRestack = "rebased" | "conflict" | "unstacked" | "unknown"

export interface GitHubAccessShape {
  readonly fetchEnv: (cwd: string, account: string | null, remoteUrl: string) => Effect.Effect<Readonly<Record<string, string | undefined>>>
  readonly pullRequest: (cwd: string, account: string | null, ref: string, repo: string | null) => Effect.Effect<PullRequestView | null, GitHubUnavailable>
  readonly restacked: (task: Task, dir: string, pushed: string, base: string) => Effect.Effect<GitHubRestack>
  readonly retarget: (task: Task, dir: string, url: string, to: string) => Effect.Effect<{ readonly moved: boolean } | { readonly error: string }>
  readonly linkStacks: (id: TaskId) => Effect.Effect<void>
}

export const noGitHubStacks = (): Pick<GitHubAccessShape, "restacked" | "retarget" | "linkStacks"> => ({
  restacked: () => Effect.succeed("unknown"),
  retarget: () => Effect.succeed({ error: "GitHub isn't available on this server" }),
  linkStacks: () => Effect.void,
})

export class GitHubAccess extends Context.Service<GitHubAccess, GitHubAccessShape>()("huntaway-server/git/GitHubAccess") {
  static readonly layerNone = Layer.succeed(
    GitHubAccess,
    GitHubAccess.of({
      fetchEnv: () => Effect.succeed({}),
      pullRequest: () => Effect.fail(new GitHubUnavailable({ reason: "GitHub isn't available on this server" })),
      ...noGitHubStacks(),
    }),
  )
}
