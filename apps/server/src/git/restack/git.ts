import type { FileSystem } from "effect"
import { Effect } from "effect"
import type { GitShape } from "../Git.ts"
import type { GitHubAccessShape } from "../GitHubAccess.ts"

export const NO_HOOKS = ["-c", "core.hooksPath=/dev/null"] as const
const REBASE_LIMIT = "5 minutes"
const PUSH_LIMIT = "120 seconds"

export interface Conflicted {
  readonly conflict: string
  readonly detail?: string | undefined
}

export const mergeBase = (g: GitShape, repo: string, a: string, b: string) =>
  g.run(repo, ["merge-base", a, b]).pipe(
    Effect.map((o) => (o.ok ? o.stdout.trim() : null)),
    Effect.orElseSucceed(() => null),
  )

export const rebase = (
  g: GitShape,
  fs: FileSystem.FileSystem,
  repo: string,
  start: string,
  head: string,
  tip: string,
): Effect.Effect<{ readonly head: string } | Conflicted> =>
  Effect.scoped(
    Effect.gen(function* () {
      const dir = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-restack-" }).pipe(Effect.orDie)
      const wt = `${dir}/wt`
      yield* Effect.addFinalizer(() =>
        Effect.andThen(g.run(repo, ["worktree", "remove", "--force", wt]).pipe(Effect.ignore), g.run(repo, ["worktree", "prune"]).pipe(Effect.ignore)),
      )
      const added = yield* g.run(repo, [...NO_HOOKS, "worktree", "add", "--detach", "--quiet", wt, head])
      if (!added.ok) return { conflict: "its commits couldn't be checked out to rebase them", detail: added.stderr.trim() } satisfies Conflicted
      const env: Record<string, string> = { GIT_EDITOR: "true", GIT_SEQUENCE_EDITOR: "true" }
      if (!(yield* g.run(repo, ["var", "GIT_COMMITTER_IDENT"])).ok) {
        const [name, email] = (yield* g.run(repo, ["log", "-1", "--format=%an%n%ae", head])).stdout.split("\n")
        env["GIT_COMMITTER_NAME"] = name !== undefined && name !== "" ? name : "Huntaway"
        env["GIT_COMMITTER_EMAIL"] = email !== undefined && email !== "" ? email : "huntaway@localhost"
      }
      const out = yield* g.run(wt, [...NO_HOOKS, "rebase", "--no-autosquash", "--no-update-refs", "--quiet", "--onto", tip, start], {
        env,
        timeout: REBASE_LIMIT,
      })
      if (!out.ok) {
        yield* g.run(wt, ["rebase", "--abort"]).pipe(Effect.ignore)
        const detail = `${out.stdout}${out.stderr}`.trim()
        return { conflict: /conflict/i.test(detail) ? "its commits conflict with it" : "git rebase failed", detail } satisfies Conflicted
      }
      return { head: (yield* g.ok(wt, ["rev-parse", "HEAD"])).trim() }
    }),
  ).pipe(Effect.catchTag("GitFailed", (e) => Effect.succeed({ conflict: "git rebase failed", detail: e.reason } satisfies Conflicted)))

export const moveBranch = (g: GitShape, repo: string, wt: string | null, local: string, to: string, from: string) =>
  Effect.gen(function* () {
    if (wt !== null) {
      if ((yield* g.commit(wt, "HEAD")) !== from) return `${wt} isn't at ${from}`
      const out = yield* g.run(wt, [...NO_HOOKS, "reset", "--keep", "--quiet", to])
      return out.ok ? null : out.stderr.trim()
    }
    const out = yield* g.run(repo, ["update-ref", "-m", "huntaway: restack", local, to, from])
    return out.ok ? null : out.stderr.trim()
  }).pipe(Effect.catchTag("GitFailed", (e) => Effect.succeed(e.reason)))

export const push = (g: GitShape, gh: GitHubAccessShape, repo: string, remote: string, merge: string, head: string, expected: string, account: string | null) =>
  Effect.gen(function* () {
    const url = yield* g.run(repo, ["remote", "get-url", remote]).pipe(
      Effect.map((o) => (o.ok ? o.stdout.trim() : "")),
      Effect.orElseSucceed(() => ""),
    )
    const env = url === "" ? {} : yield* gh.fetchEnv(repo, account, url)
    const out = yield* g.run(repo, ["push", "--quiet", "--no-verify", `--force-with-lease=${merge}:${expected}`, remote, `${head}:${merge}`], {
      env,
      timeout: PUSH_LIMIT,
    })
    return out.ok ? null : out.stderr.trim() || "git push failed"
  }).pipe(Effect.catchTag("GitFailed", (e) => Effect.succeed(e.code === null && e.reason.startsWith("timed out") ? "git push timed out" : e.reason)))
