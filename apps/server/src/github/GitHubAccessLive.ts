import { Effect, Layer, Option, Schema } from "effect"
import { GitHubAccess, GitHubUnavailable, noGitHubStacks, PullRequestView } from "../git/GitHubAccess.ts"
import { Gh } from "./Gh.ts"
import { GhStacks } from "./GhStacks.ts"

const FIELDS = "state,headRefName,baseRefName,headRefOid,isCrossRepository,url"
const NONE = /no pull requests? found|could not resolve to a pullrequest/i
const decodeView = Schema.decodeOption(Schema.fromJsonString(PullRequestView))

const accessOf = (gh: Gh["Service"]) =>
  GitHubAccess.of({
    fetchEnv: gh.fetchEnv,
    ...noGitHubStacks(),
    pullRequest: Effect.fn("GitHubAccess.pullRequest")(function* (cwd: string, account: string | null, ref: string, repo: string | null) {
      const args = ["pr", "view", ref, ...(repo === null ? [] : ["--repo", repo]), "--json", FIELDS]
      const out = yield* gh.gh(args, { cwd, account, timeout: "30 seconds" }).pipe(Effect.mapError((e) => new GitHubUnavailable({ reason: e.message })))
      if (out.code === 0) {
        const view = decodeView(out.stdout)
        if (Option.isNone(view)) return yield* new GitHubUnavailable({ reason: `unexpected answer from gh: ${out.stdout.trim().slice(0, 200)}` })
        return view.value
      }
      if (NONE.test(out.stderr)) return null
      return yield* new GitHubUnavailable({ reason: out.stderr.trim() === "" ? `gh pr view exited with ${String(out.code)}` : out.stderr.trim() })
    }),
  })

export const GitHubAccessLive = Layer.effect(GitHubAccess, Effect.map(Gh, accessOf))

export const GitHubAccessStacked = Layer.effect(
  GitHubAccess,
  Effect.gen(function* () {
    const stacks = yield* GhStacks
    return GitHubAccess.of({ ...accessOf(yield* Gh), restacked: stacks.restacked, retarget: stacks.retarget, linkStacks: stacks.link })
  }),
)
