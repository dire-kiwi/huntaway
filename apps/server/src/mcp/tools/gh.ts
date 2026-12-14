import { Effect, Schema } from "effect"
import { Tool } from "effect/ai"
import { parseAccount } from "@huntaway/shared"
import { Gh } from "../../github/Gh.ts"
import type { GhOutput, GhRun } from "../../github/Gh.ts"
import { MergeGate } from "../../merge/MergeGate.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { McpServers } from "../McpServers.ts"
import { Rerunnable, ToolError } from "../tool.ts"
import type { LocalCaller } from "../tool.ts"
import { opt, optAnn, optBool, optStr, optStrArr, str, strArr } from "../toolHelpers.ts"
import { threadTool } from "./common.ts"

const repo = optStr("OWNER/REPO, if not the working directory's repository")
const dir = optStr("Directory to run in (defaults to your working directory)")
const pr = optStr("Pull request number, URL or branch; defaults to the current branch's")
const issue = str("Issue number or URL")
const limit = optAnn(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 1000 })), "At most this many (default 30)")
const markdown = str("Markdown")

export const GhContent = Schema.Struct({ content: Schema.Array(Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })), isError: Schema.Boolean })
export type GhContent = typeof GhContent.Type

const ghTool = <const Name extends string, const Fields extends Schema.Struct.Fields>(name: Name, description: string, fields: Fields) =>
  Tool.make(name, { description, parameters: Schema.Struct({ ...fields, repo, dir }), success: GhContent })
const readOnlyTool = <const Name extends string, const Fields extends Schema.Struct.Fields>(name: Name, description: string, fields: Fields) =>
  ghTool(name, description, fields).annotate(Tool.Readonly, true).annotate(Rerunnable, true)

export const PrCreate = ghTool(
  "pr_create",
  "Open a pull request for the current branch (push it first, e.g. with git_push). Without a title, gh fills the title and body from the commits.",
  {
    title: optStr(),
    body: opt(markdown),
    base: optStr("Branch to merge into (defaults to the repository's default branch)"),
    head: optStr("Branch to merge from (defaults to the current branch)"),
    draft: optBool(),
  },
)
export const PrView = readOnlyTool(
  "pr_view",
  "A pull request's details as JSON: state, branches, mergeability, review decision, checks and body; with comments, its comments and reviews too.",
  { pr, comments: optBool() },
)
export const PrList = readOnlyTool("pr_list", "List pull requests as JSON.", {
  state: optAnn(Schema.Literals(["open", "closed", "merged", "all"]), "Default open"),
  head: optStr("Only PRs from this branch"),
  base: optStr("Only PRs into this branch"),
  author: optStr("Only PRs by this user (@me for yourself)"),
  search: optStr("GitHub search query"),
  limit,
})
export const PrChecks = readOnlyTool("pr_checks", "A pull request's CI checks as JSON (name, state, bucket pass/fail/pending/skipping, link).", { pr })
export const PrDiff = readOnlyTool("pr_diff", "A pull request's diff.", { pr, name_only: optBool("Only the names of the changed files") })
export const PrComment = ghTool("pr_comment", "Comment on a pull request.", { pr, body: markdown })
export const PrEdit = ghTool("pr_edit", "Change a pull request's title, body or base branch.", { pr, title: optStr(), body: optStr(), base: optStr() })
export const PrMerge = ghTool(
  "pr_merge",
  "Merge a pull request on GitHub. This doesn't touch local branches or worktrees. One in a stack on GitHub (a stacked pull " +
    "request) is merged with GitHub's merge-async API, which those need, once those below it are merged.",
  {
    pr,
    method: optAnn(Schema.Literals(["merge", "squash", "rebase"]), "Default merge"),
    auto: optBool("Merge once the required checks pass, instead of now"),
    delete_branch: optBool("Delete the PR's branch on GitHub after merging (not with auto, or for a PR from a fork)"),
  },
)
export const IssueView = readOnlyTool("issue_view", "An issue's details as JSON; with comments, its comments too.", { issue, comments: optBool() })
export const IssueList = readOnlyTool("issue_list", "List issues as JSON.", {
  state: optAnn(Schema.Literals(["open", "closed", "all"]), "Default open"),
  label: optStr(),
  assignee: optStr("@me for yourself"),
  search: optStr("GitHub search query"),
  limit,
})
export const IssueCreate = ghTool("issue_create", "Open an issue.", { title: Schema.String, body: opt(markdown), labels: optStrArr() })
export const IssueComment = ghTool("issue_comment", "Comment on an issue.", { issue, body: markdown })
export const RunList = readOnlyTool("run_list", "List recent GitHub Actions workflow runs as JSON.", {
  branch: optStr(),
  workflow: optStr("Workflow name or file"),
  limit,
})
export const RunView = readOnlyTool("run_view", "A workflow run's jobs and steps, or with log_failed, the logs of its failed steps.", {
  run_id: str("The run's id (databaseId in run_list)"),
  log_failed: optBool(),
})
export const Api = ghTool("api", "Call the GitHub REST API (gh api). {owner} and {repo} in the endpoint are filled in from the repository.", {
  endpoint: str("e.g. repos/{owner}/{repo}/pulls/1/comments, or graphql"),
  method: optAnn(Schema.Literals(["GET", "POST", "PATCH", "PUT", "DELETE"]), "Default GET (POST when there are fields)"),
  fields: optAnn(
    Schema.Record(Schema.String, Schema.Unknown),
    "Parameters: query parameters for GET, otherwise the request body. Strings are sent as they are; numbers, booleans and null as JSON.",
  ),
  jq: optStr("jq expression to filter the response with"),
  paginate: optBool("Fetch every page"),
})
export const GhCommand = ghTool("gh", "Run any gh command, for what the other tools don't cover. Nothing is interactive: pass everything as arguments.", {
  args: strArr('gh\'s arguments, e.g. ["release", "list"]'),
})
export const GitPush = ghTool("git_push", "Push a branch with git, outside the sandbox and with the user's git credentials.", {
  remote: optStr("Default origin"),
  branch: optStr("Default the current branch"),
  force_with_lease: optBool("Overwrite the remote branch if it hasn't changed since you last fetched it"),
})

export const GH_TOOLS = [
  PrCreate,
  PrView,
  PrList,
  PrChecks,
  PrDiff,
  PrComment,
  PrEdit,
  PrMerge,
  IssueView,
  IssueList,
  IssueCreate,
  IssueComment,
  RunList,
  RunView,
  Api,
  GhCommand,
  GitPush,
] as const

const content = (out: GhOutput): GhContent => ({ content: [{ type: "text", text: out.text }], isError: out.failed })

export const ghTools = Effect.gen(function* () {
  const gh = yield* Gh
  const dirs = yield* RunDir
  const gate = yield* MergeGate

  const runOf = Effect.fnUntraced(function* (caller: LocalCaller): Effect.fn.Return<GhRun, ToolError> {
    const settings = yield* dirs.mcpRun(caller.run.id)
    const name = settings?.github_account ?? null
    const account = name === null ? null : parseAccount(name)
    if (name !== null && account === null) return yield* ToolError.other(`the GitHub account ${name} isn't one gh can use`)
    return { cwd: settings === null || settings.cwd === "" ? null : settings.cwd, account, mergeGate: gate.blocked(caller.task.id) }
  })

  const handle = (tool: Tool.Any) => (params: unknown, caller: LocalCaller) =>
    runOf(caller).pipe(
      Effect.flatMap((run) => gh.run(tool.name, typeof params === "object" && params !== null ? { ...params } : {}, run)),
      Effect.map(content),
      Effect.catchTag("GhRefused", (e) => Effect.fail(ToolError.other(e.message))),
    )

  const r = (t: Parameters<typeof threadTool>[0]) => threadTool(t, handle(t))
  return [
    r(PrCreate),
    r(PrView),
    r(PrList),
    r(PrChecks),
    r(PrDiff),
    r(PrComment),
    r(PrEdit),
    r(PrMerge),
    r(IssueView),
    r(IssueList),
    r(IssueCreate),
    r(IssueComment),
    r(RunList),
    r(RunView),
    r(Api),
    r(GhCommand),
    r(GitPush),
  ]
})

export const GhTools = McpServers.register("gh", ghTools)
