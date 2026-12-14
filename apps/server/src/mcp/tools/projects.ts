import { Effect, Option, Schema } from "effect"
import { AgentConfigId, PermissionMode, Status, WatchPullRequests } from "@huntaway/contracts"
import type { Profile, Project, ProjectPatch, Reviewer } from "@huntaway/contracts"
import { projectMerge, projectReview, projectStart } from "../../agents/prompts/project.ts"
import { toJson } from "../../platform/columns.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { ProjectRepo } from "../../projects/ProjectRepo.ts"
import { makeReach } from "../resolve.ts"
import type { Reach } from "../resolve.ts"
import { Blank, ToolError } from "../tool.ts"
import { boardDef, optAnn, optBool, optStr, optStrArr, READ_FLAGS, str } from "../toolHelpers.ts"
import { boardTool, given, optProfile, optProject } from "./common.ts"
import type { JsonObject } from "./common.ts"

const agentRefFields = { claude_config_id: optStr(), model: optStr(), effort: optStr() }
const ReviewerArg = Schema.Struct({ ...agentRefFields, prompt: optStr(), skills: optStrArr() })
const SummarizerArg = Schema.Struct({ ...agentRefFields, name: optStr(), skills: optStrArr(), prompt: optStr() })

export const ListProjects = boardDef(
  "list_projects",
  "List projects (id, key, name, repository path, profile, host) on every board you can use: your own profile's and those of other profiles (e.g. work, personal) that let your agents in, on every linked host. Projects the user has archived are left out. Check here before creating a project: one the user names may be on another profile's board.",
  { profile: optProfile },
  READ_FLAGS,
)

export const GetProject = boardDef(
  "get_project",
  "Get a project's settings, including its prompt instructions (see update_project).",
  { project_id: optProject, profile: optProfile },
  READ_FLAGS,
)

export const UpdateProject = boardDef(
  "update_project",
  "Change a project's settings; leave out the ones to keep. The prompt instructions are what the board tells agents as a task moves across the board, " +
    "and each replaces a default: start_prompt is sent to a task's agent when it starts (moving to in_progress), after the task's " +
    "title and description; review_prompt tells the reviewer what to look for when the task moves to in_review, after where its " +
    "changes are (the board adds how to report the verdict); merge_prompt tells the agent how to merge when the task moves to " +
    "ready_for_merge, after which branch to merge into which (the board adds asking the user if it can't, stepping out of the merge queue to make changes, and setting the task to " +
    "done). An empty string resets a prompt, base_branch, model, output_style, github_account, pr_preview_url or permission_mode to the default. Only change these when asked. " +
    "Changing permission_mode, github_account, claude_config_ids, a script, repo_path (and move_repo), use_worktrees or worktrees_root asks the user to approve the whole change first " +
    "(say why in reason): the call waits for their answer, and if they don't approve it nothing changes.",
  {
    project_id: optProject,
    profile: optProfile,
    name: optStr("The project's display name"),
    key: optStr(
      "The prefix of the project's task keys (e.g. ABC for ABC-12), letters and digits. Its tasks' keys change with it; the old keys still find them, and stay the project's.",
    ),
    base_branch: optStr("The branch new task branches start from and merge into"),
    model: optStr("The model the project's agents use, over the profile's and host's default"),
    output_style: optStr("The output style its Claude tasks use, over the profile's default; empty string follows the profile"),
    claude_config_ids: optAnn(
      Schema.NullOr(Schema.Array(Schema.String)),
      "Needs approval. Agent config ids the project's tasks can use (overrides the profile's); null or [] follows the profile",
    ),
    github_account: optStr("Needs approval. GitHub account its gh tools act as (login, or HOST/LOGIN); empty string follows the profile"),
    start_prompt: optStr(),
    review_prompt: optStr(),
    merge_prompt: optStr(),
    auto_review: optBool("Review each task's changes when it moves to in_review"),
    review_rounds: optAnn(
      Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 20 })),
      "How many times in a row a review's serious issues go back to the agent to fix before the task is left for the user",
    ),
    group_name: optStr(
      "The sidebar group the project is in, shared with the host's other projects of that group name; an empty string takes it out of its group",
    ),
    reviewers: optAnn(
      Schema.NullOr(Schema.Array(ReviewerArg).check(Schema.isMaxLength(6))),
      "Who reviews each task, each in its own review thread; their serious issues are combined. An empty list uses the profile's reviewers (by default one reviewer with the task's own config). claude_config_id is an agent config's id (omit it for the task's config), model and effort override the defaults. prompt replaces the project's review_prompt for this reviewer (what it looks for), and skills are names of skills it uses (named in its prompt); the board's own (a project's own or global ones) among them are on in its thread whether or not they are for the project.",
    ),
    permission_mode: optAnn(
      Schema.Union([PermissionMode, Blank]),
      "Needs approval. What the project's agents may do without asking the user, over the host's default",
    ),
    setup_script: optStr("Needs approval. Runs in a task's new worktree"),
    teardown_script: optStr("Needs approval. Runs in a task's worktree before it's removed"),
    copy_files: optStr(
      "Needs approval. Git-ignored files copied into each new worktree from the repository folder before the setup script, as .gitignore-style patterns, one per line (.env, /config/local.json, !*.bak), like a .worktreeinclude file (which is read too). Only files git ignores are copied, and none the worktree already has.",
    ),
    link_folders: optStr(
      "Needs approval. Git-ignored folders of the repository (paths relative to it, one per line, e.g. models/cache) symlinked into each new worktree instead of copied, so changes in them change the original",
    ),
    status_script: optStr("Needs approval. Runs whenever one of the project's tasks changes status"),
    status_scripts: optAnn(
      Schema.Record(Schema.String, Schema.String),
      "Needs approval. A script per status (the keys), run when a task moves into it; replaces them all, and a blank script is none",
    ),
    repo_path: optStr(
      "Needs approval. The project's repository folder, e.g. after the folder was moved or renamed: it must be the same repository (or, with move_repo, a path that doesn't exist yet). Task worktrees are reconnected to it.",
    ),
    move_repo: optBool(
      "Needs approval. With repo_path, move the repository folder from where it is now to repo_path, rather than pointing the project at a folder that has already moved. The project's agents must not be running.",
    ),
    pull_requests: optBool("Whether agents open a pull request when the repository is on GitHub"),
    watch_pull_requests: optAnn(WatchPullRequests, "Which news of an In review task's pull request wakes its agent: off, failures, or all"),
    pr_preview_url: optStr("Preview URL template for pull requests, with {pr} for the PR number; empty string clears it"),
    merge_approval: optAnn(Schema.NullOr(Schema.Boolean), "Whether merges wait for the user's approval of a summary; null follows the profile"),
    require_pr_approval: optAnn(Schema.NullOr(Schema.Boolean), "Whether Ready for merge needs an approving review on GitHub; null follows the profile"),
    done_when_merged: optBool("Move a task in In review or Needs attention to Done when its pull request is merged on GitHub"),
    archived: optBool("Archive the project (true, refused while one of its agents runs) or unarchive it (false)"),
    use_worktrees: optBool("Needs approval. Whether new tasks get a git worktree of their own"),
    worktrees_root: optStr("Needs approval. The folder tasks' worktrees go in"),
    reason: optStr("Why you're making the change, shown to the user when it needs their approval"),
    use_workflows: optBool(
      "Whether the project's workflows take its tasks across the board instead of the board's own handling: tasks entering columns start them, and auto_review, review_rounds, reviewers, auto_summary and summarizers don't run (turning it on moves them into a workflow, unless one that's on has an in_review step already). Off, its workflows only run by hand (run_workflow).",
    ),
    auto_summary: optBool("Once a task's review passes, have an agent summarise its changes for the user to read before merging"),
    summarizer: optAnn(
      Schema.NullOr(Schema.Struct(agentRefFields)),
      "The one summarizer, for when there's only one: the same as summarizers with a list of one, and null the same as an empty list. Prefer summarizers.",
    ),
    summarizers: optAnn(
      Schema.NullOr(Schema.Array(SummarizerArg)),
      "Who writes those summaries, each in a thread of its own, so which skills and prompts summarise best can be compared: claude_config_id is an agent config's id (omit it for the task's config), model and effort override the defaults; name says which is which where the summaries are shown; skills are skills it uses while writing (their names, e.g. \"summarize-changes\"); prompt replaces the board's instructions on how to write the summary. [{}] is one with the task's config and the defaults; an empty list or null uses the profile's summarizers.",
    ),
  },
  { approval: "project" },
)

export const CreateProject = boardDef(
  "create_project",
  "Add a project (a local repository directory) to your profile's board (or, with profile, to that profile's). A missing directory is created. Only when the user asks for a new project: first check list_projects, since the project may already be on another profile's board, and if it might be on a board you can't use, ask the user instead. " +
    "It asks the user to approve the folder first (say why in reason): the call waits for their answer, and if they don't approve it nothing is added.",
  {
    name: optStr(),
    repo_path: str("The folder, as an absolute path or starting with ~/"),
    profile: optProfile,
    reason: optStr("Why you're adding it, shown to the user when they're asked to approve it"),
  },
  { approval: "project" },
)

const reviewer = (r: typeof SummarizerArg.Type): Reviewer => ({
  claude_config_id: r.claude_config_id === undefined ? null : AgentConfigId.make(r.claude_config_id),
  model: r.model ?? null,
  effort: r.effort ?? null,
  ...(r.name === undefined ? {} : { name: r.name }),
  ...(r.skills === undefined ? {} : { skills: r.skills }),
  ...(r.prompt === undefined ? {} : { prompt: r.prompt }),
})

const isStatus = Schema.is(Status)
const STR_PATCH_KEYS = [
  "start_prompt",
  "review_prompt",
  "merge_prompt",
  "setup_script",
  "teardown_script",
  "status_script",
  "group_name",
  "copy_files",
  "link_folders",
  "worktrees_root",
] as const
const BOOL_PATCH_KEYS = ["auto_review", "auto_summary", "use_workflows", "use_worktrees", "move_repo", "pull_requests", "done_when_merged", "archived"] as const

export const projectPatch = Effect.fnUntraced(function* (params: typeof UpdateProject.parametersSchema.Type) {
  const patch: { -readonly [K in keyof ProjectPatch]?: ProjectPatch[K] } = {}
  for (const k of ["name", "key", "repo_path"] as const) {
    const v = params[k]
    if (v === undefined) continue
    if (v.trim() === "") return yield* ToolError.other(`${k} can't be blank`)
    patch[k] = v
  }
  if (params.base_branch !== undefined) patch.base_branch = given(params.base_branch)
  if (params.model !== undefined) patch.model = given(params.model)
  if (params.output_style !== undefined) patch.output_style = given(params.output_style)
  if (params.github_account !== undefined) patch.github_account = given(params.github_account)
  if (params.pr_preview_url !== undefined) patch.pr_preview_url = given(params.pr_preview_url)
  if (params.permission_mode !== undefined) patch.permission_mode = params.permission_mode === "" ? null : params.permission_mode
  if (params.claude_config_ids !== undefined)
    patch.claude_config_ids = params.claude_config_ids === null ? null : params.claude_config_ids.map((id) => AgentConfigId.make(id))
  for (const k of STR_PATCH_KEYS) if (params[k] !== undefined) patch[k] = params[k]
  for (const k of BOOL_PATCH_KEYS) if (params[k] !== undefined) patch[k] = params[k]
  if (params.watch_pull_requests !== undefined) patch.watch_pull_requests = params.watch_pull_requests
  if (params.merge_approval !== undefined) patch.merge_approval = params.merge_approval
  if (params.require_pr_approval !== undefined) patch.require_pr_approval = params.require_pr_approval
  if (params.review_rounds !== undefined) patch.review_rounds = params.review_rounds
  if (params.reviewers !== undefined) patch.reviewers = params.reviewers === null ? [] : params.reviewers.map(reviewer)
  if (params.summarizers !== undefined) patch.summarizers = params.summarizers === null ? [] : params.summarizers.map(reviewer)
  else if (params.summarizer !== undefined) patch.summarizers = params.summarizer === null ? [] : [reviewer(params.summarizer)]
  if (params.status_scripts !== undefined) {
    const scripts: { [K in Status]?: string } = {}
    for (const [status, script] of Object.entries(params.status_scripts).toSorted(([a], [b]) => a.localeCompare(b))) {
      if (!isStatus(status)) {
        return yield* ToolError.other(
          `unknown status ${yield* toJson(status)} in status_scripts; statuses are [${(yield* Effect.forEach(Status.literals, toJson, { concurrency: 1 })).join(", ")}]`,
        )
      }
      scripts[status] = script
    }
    patch.status_scripts = scripts
  }
  if (Object.keys(patch).length === 0) return yield* ToolError.other("nothing to change")
  return patch
})

const SETTINGS_KEYS = [
  "former_keys",
  "base_branch",
  "model",
  "claude_config_ids",
  "unlimited_agent_messages",
  "github_account",
  "permission_mode",
  "use_worktrees",
  "worktrees_root",
  "setup_script",
  "teardown_script",
  "copy_files",
  "link_folders",
  "status_script",
  "status_scripts",
  "is_git",
  "auto_review",
  "use_workflows",
  "review_rounds",
  "pull_requests",
  "watch_pull_requests",
  "pr_preview_url",
  "merge_approval",
  "require_pr_approval",
  "done_when_merged",
  "reviewers",
  "auto_summary",
  "summarizers",
  "group_name",
] as const

export const projectJson = (reach: Reach, p: Project, board: Profile): JsonObject => ({
  id: p.id,
  key: p.key,
  name: p.name,
  repo_path: p.repo_path,
  profile: board.name,
  host: reach.hostName,
})

export const projectSettingsJson = (reach: Reach, p: Project, board: Profile, configs?: ReadonlyArray<AgentConfigRow>): JsonObject => ({
  ...projectJson(reach, p, board),
  ...Object.fromEntries(SETTINGS_KEYS.map((k) => [k, p[k]])),
  ...(configs === undefined ? {} : { agent_configs: configs.map((c, i) => ({ id: c.id, name: c.name, agent: c.agent, default: i === 0 })) }),
  output_style: p.output_style ?? null,
  profile_reviewers: board.reviewers,
  profile_summarizers: board.summarizers,
  archived: p.archived_at !== null,
  start_prompt: { instructions: projectStart(p), default: p.start_prompt === null },
  review_prompt: { instructions: projectReview(p), default: p.review_prompt === null },
  merge_prompt: { instructions: projectMerge(p), default: p.merge_prompt === null },
})

export const projectTools = Effect.gen(function* () {
  const reach = yield* makeReach
  const projects = yield* ProjectRepo
  const configs = yield* AgentConfigRepo

  const boardOf = (p: Project) =>
    Effect.filterOrFail(
      reach.profile(p.profile_id),
      (b) => b !== null,
      () => ToolError.notFound("profile"),
    )

  const configsOf = Effect.fnUntraced(function* (p: Project, board: Profile): Effect.fn.Return<ReadonlyArray<AgentConfigRow>> {
    const ids = p.claude_config_ids !== null && p.claude_config_ids.length > 0 ? p.claude_config_ids : board.claude_config_ids
    const rows = yield* Effect.forEach(ids, (id) => configs.get(id), { concurrency: 1 })
    return rows.flatMap((r) => (Option.isSome(r) ? [r.value] : []))
  })

  const listProjects = boardTool(ListProjects, (params, caller) =>
    Effect.gen(function* () {
      const out: Array<JsonObject> = []
      for (const b of yield* reach.pickBoards(caller, given(params.profile))) {
        for (const p of yield* projects.list(b.id)) if (p.archived_at === null) out.push(projectJson(reach, p, b))
      }
      return out
    }),
  )

  const getProject = boardTool(GetProject, (params, caller) =>
    Effect.gen(function* () {
      const p = yield* reach.projectOrOwn(caller, given(params.project_id), given(params.profile))
      const board = yield* boardOf(p)
      return projectSettingsJson(reach, p, board, yield* configsOf(p, board))
    }),
  )

  return { listProjects, getProject }
})

export const PROJECT_NULLABLE: ReadonlySet<string> = new Set([
  "reviewers",
  "summarizer",
  "summarizers",
  "claude_config_ids",
  "merge_approval",
  "require_pr_approval",
])
