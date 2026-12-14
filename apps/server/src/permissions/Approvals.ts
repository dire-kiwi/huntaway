import { Context, Effect, FileSystem, Layer, Option, Predicate, Result, Schema, Stream } from "effect"
import { Invalid, ProfileId, ProjectId, ProjectPatch, TaskId } from "@huntaway/contracts"
import type { Profile, Project, Task } from "@huntaway/contracts"
import { Relocation } from "../git/Relocation.ts"
import { Events } from "../platform/Events.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { newProjectKey } from "../projects/keys.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { Projects } from "../projects/Projects.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { expandTilde } from "../settings/Folders.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { field, makeApprovalContext, readApproved, textOf } from "./approvalFlow.ts"
import { Permissions } from "./Permissions.ts"
import type { Asker } from "./Permissions.ts"

export class NotApproved extends Schema.TaggedError<NotApproved, { readonly brand: unique symbol }>()("NotApproved", { message: Schema.String }) {}

export const AGENT_FIELDS: ReadonlyArray<string> = [
  "name",
  "key",
  "base_branch",
  "model",
  "output_style",
  "start_prompt",
  "review_prompt",
  "merge_prompt",
  "auto_review",
  "review_rounds",
  "reviewers",
  "auto_summary",
  "summarizers",
  "use_workflows",
  "group_name",
  "pull_requests",
  "watch_pull_requests",
  "pr_preview_url",
  "merge_approval",
  "require_pr_approval",
  "done_when_merged",
  "archived",
]
export const APPROVAL_FIELDS: ReadonlyArray<string> = [
  "permission_mode",
  "github_account",
  "claude_config_ids",
  "setup_script",
  "teardown_script",
  "copy_files",
  "link_folders",
  "status_script",
  "status_scripts",
  "repo_path",
  "move_repo",
  "use_worktrees",
  "worktrees_root",
]
const FIELD_ORDER: ReadonlyArray<string> = [
  "name",
  "key",
  "repo_path",
  "base_branch",
  "setup_script",
  "teardown_script",
  "status_script",
  "status_scripts",
  "use_worktrees",
  "permission_mode",
  "model",
  "output_style",
  "claude_config_ids",
  "github_account",
  "worktrees_root",
  "auto_review",
  "review_rounds",
  "reviewers",
  "auto_summary",
  "summarizers",
  "start_prompt",
  "review_prompt",
  "merge_prompt",
  "group_name",
  "use_workflows",
  "pull_requests",
  "watch_pull_requests",
  "pr_preview_url",
  "merge_approval",
  "require_pr_approval",
  "done_when_merged",
  "archived",
  "copy_files",
  "link_folders",
]

export interface CreationRequest {
  readonly board: Profile
  readonly name: string | null
  readonly repo_path: string
  readonly reason: string | null
}
export interface ChangeRequest {
  readonly project: Project
  readonly patch: ProjectPatch
  readonly reason: string | null
}
export interface DeletionRequest {
  readonly task: Task
  readonly deleteBranch: boolean
  readonly reason: string | null
}
export type Deleted =
  | { readonly deleted: true; readonly key: string; readonly title: string }
  | { readonly deleted: false; readonly key: string; readonly note: string }

const projectValue = (proj: Project, k: string): unknown => (k === "archived" ? proj.archived_at !== null : (field(proj, k) ?? null))

export const sameJson = (a: unknown, b: unknown): boolean => {
  if (a === b) return true
  if (Array.isArray(a) || Array.isArray(b)) return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((x, i) => sameJson(x, b[i]))
  if (!Predicate.isObject(a) || !Predicate.isObject(b)) return (a ?? null) === (b ?? null)
  const keys = new Set([...Object.keys(a), ...Object.keys(b)].filter((k) => a[k] !== undefined || b[k] !== undefined))
  return [...keys].every((k) => sameJson(a[k], b[k]))
}

export const approvalWhat = (tool: string, input: unknown): string => {
  if (tool === "create_project") return `adding ${textOf(input, "the folder", "repo_path")} as a project`
  if (tool === "delete_task") return `deleting ${textOf(input, "the task", "delete", "key")}`
  const changes = field(input, "changes")
  return `changing ${(Array.isArray(changes) ? changes : [])
    .filter((c) => field(c, "needs_approval") === true)
    .map((c) => textOf(c, "", "field"))
    .join(", ")}`
}

const NOTHING: Readonly<Record<string, string>> = { create_project: "added", delete_task: "deleted", update_project: "changed" }
const NO_THREAD: Readonly<Record<string, readonly [string, string]>> = {
  create_project: ["board", "ask the user to add it on the board"],
  delete_task: ["task", "ask the user to delete it on the board"],
  update_project: ["project", "ask the user to do it in the project's settings"],
}

export const approvalElsewhere = (tool: string, input: unknown): string => {
  const [of, instead] = NO_THREAD[tool] ?? ["project", "ask the user to do it in the project's settings"]
  return `${approvalWhat(tool, input)} needs the user's approval, which only an agent on the ${of}'s own host can ask for; ${instead}`
}

const SavedChange = Schema.Struct({ project: Schema.Struct({ id: ProjectId }), apply: ProjectPatch })
const SavedCreation = Schema.Struct({ apply: Schema.Struct({ profile_id: ProfileId, name: Schema.String, repo_path: Schema.String }) })
const SavedDeletion = Schema.Struct({ delete: Schema.Struct({ id: TaskId, key: Schema.String }), delete_branch: Schema.optional(Schema.Boolean) })
const badFolder = (reason: string) => new Invalid({ field: "repo_path", reason })
const asPath = (parts: ReadonlyArray<string>) => `/${parts.join("/")}`
const notApproved = (message: string) => new NotApproved({ message })

export class Approvals extends Context.Service<Approvals>()("huntaway-server/permissions/Approvals", {
  make: Effect.gen(function* () {
    const flow = yield* makeApprovalContext
    const projects = yield* Projects
    const relocation = yield* Relocation
    const projectRepo = yield* ProjectRepo
    const runs = yield* Runs
    const deletions = yield* TaskDeletion
    const settings = yield* HostSettings
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const config = yield* ServerConfig

    const ask = (asker: Asker | null, kind: "project" | "delete_task", tool: string, input: unknown) =>
      asker === null
        ? Effect.fail(notApproved(approvalElsewhere(tool, input)))
        : flow.ask({ asker, kind, tool, input, what: approvalWhat(tool, input), nothing: NOTHING[tool] ?? "changed", onDeny: notApproved })

    const exists = (p: string) => fs.exists(p).pipe(Effect.orElseSucceed(() => false))

    const creation = Effect.fnUntraced(function* (asker: Asker | null, r: CreationRequest) {
      const given = expandTilde(r.repo_path.trim(), config.home)
      if (!given.startsWith("/")) return yield* badFolder("repo_path must be an absolute path, or start with ~/")
      const missing: Array<string> = []
      const existing = given.split("/").filter((x) => x !== "" && x !== ".")
      while (!(yield* exists(asPath(existing)))) {
        const last = existing.at(-1)
        if (last === undefined || last === "..") return yield* badFolder(`${given} isn't a folder that exists or can be created`)
        missing.push(last)
        existing.pop()
      }
      const base = yield* fs.realPath(asPath(existing)).pipe(Effect.mapError((e) => badFolder(`${asPath(existing)}: ${e.message}`)))
      const path = [base.replace(/\/+$/, ""), ...missing.toReversed()].join("/") || "/"
      if (
        missing.length === 0 &&
        !(yield* fs.stat(path).pipe(
          Effect.map((s) => s.type === "Directory"),
          Effect.orElseSucceed(() => false),
        ))
      )
        return yield* badFolder(`${path} is not a directory`)
      const fileName = path.split("/").findLast((x) => x !== "")
      const name = r.name?.trim() || (fileName !== undefined && fileName !== ".." ? fileName : "Project")
      const key = newProjectKey(yield* projectRepo.list(r.board.id), name)
      const git =
        missing.length === 0 &&
        (yield* proc.run("git", ["-C", path, "rev-parse", "--git-dir"], { timeout: "20 seconds" }).pipe(
          Effect.map((o) => o.code === 0),
          Effect.orElseSucceed(() => false),
        ))
      return {
        op: "create",
        project: { id: "", key, name, host: flow.hostName },
        task: yield* flow.askedBy(asker),
        board: r.board.name,
        repo_path: path,
        exists: missing.length === 0,
        git,
        permission_mode: (yield* settings.get).default_permission_mode ?? "default",
        changes: [
          { field: "name", from: null, to: name, needs_approval: false },
          { field: "repo_path", from: null, to: path, needs_approval: true },
        ],
        apply: { profile_id: r.board.id, name, repo_path: path },
        reason: r.reason,
      }
    })

    const createProject = Effect.fn("Approvals.createProject")(function* <E>(asker: Asker | null, request: Effect.Effect<CreationRequest, E>) {
      const before = yield* flow.saved(asker)
      const input = Option.isSome(before) ? before.value : yield* creation(asker, yield* request)
      const { apply } = yield* readApproved(SavedCreation, yield* ask(asker, "project", "create_project", input))
      return yield* projects.create(apply)
    })

    const change = Effect.fnUntraced(function* (asker: Asker | null, r: ChangeRequest) {
      const { move_repo: moveRepo, ...patch } = r.patch
      if (Object.keys(patch).length === 0 && moveRepo === undefined) return yield* new Invalid({ field: "patch", reason: "nothing to change" })
      const p = r.project
      const after = yield* projects.preview(p.id, patch)
      const changed: Array<string> = FIELD_ORDER.filter((k) => Object.hasOwn(patch, k) && !sameJson(projectValue(p, k), projectValue(after, k)))
      if (changed.includes("repo_path")) {
        yield* relocation.check(p, after.repo_path, moveRepo === true)
        if (moveRepo === true) changed.push("move_repo")
      } else if (moveRepo === true) return yield* new Invalid({ field: "move_repo", reason: "move_repo needs a new repo_path to move the folder to" })
      const apply = Object.fromEntries(changed.map((k) => [k, k === "move_repo" ? true : (Object.entries(patch).find(([n]) => n === k)?.[1] ?? null)]))
      const changes = changed.map((k) =>
        k === "move_repo"
          ? { field: k, from: false, to: true, needs_approval: true }
          : { field: k, from: projectValue(p, k), to: projectValue(after, k), needs_approval: APPROVAL_FIELDS.includes(k) },
      )
      return {
        asks: changed.some((k) => APPROVAL_FIELDS.includes(k)),
        input: { project: flow.projectRef(p), task: yield* flow.askedBy(asker), changes, apply, reason: r.reason },
      }
    })

    const applyChange = Effect.fnUntraced(function* (input: unknown) {
      const { project, apply } = yield* readApproved(SavedChange, input)
      return Object.keys(apply).length === 0 ? yield* projects.get(project.id) : yield* relocation.update(project.id, apply)
    })

    const updateProject = Effect.fn("Approvals.updateProject")(function* <E>(asker: Asker | null, request: Effect.Effect<ChangeRequest, E>) {
      const before = yield* flow.saved(asker)
      if (Option.isSome(before)) return yield* applyChange(yield* ask(asker, "project", "update_project", before.value))
      const { asks, input } = yield* change(asker, yield* request)
      return yield* applyChange(asks ? yield* ask(asker, "project", "update_project", input) : input)
    })

    const deletion = Effect.fnUntraced(function* (asker: Asker | null, r: DeletionRequest) {
      const t = r.task
      if (t.kind === "task" && t.task_type === "assistant") return yield* new Invalid({ field: "task_id", reason: "the profile's assistant can't be deleted" })
      if (t.id === asker?.run.task_id) return yield* new Invalid({ field: "task_id", reason: "you can't delete your own task" })
      const project = t.project_id === null ? null : yield* projectRepo.get(t.project_id)
      return {
        project: project === null || Option.isNone(project) ? null : flow.projectRef(project.value),
        task: yield* flow.askedBy(asker),
        delete: { id: t.id, key: t.key, title: t.title, status: t.status, branch: t.branch, running: yield* runs.isRunning(t.id) },
        delete_branch: r.deleteBranch,
        reason: r.reason,
      }
    })

    const deleteTask = Effect.fn("Approvals.deleteTask")(function* <E>(asker: Asker | null, request: Effect.Effect<DeletionRequest, E>) {
      const before = yield* flow.saved(asker)
      const input = Option.isSome(before) ? before.value : yield* deletion(asker, yield* request)
      const { delete: doomed, delete_branch: deleteBranch } = yield* readApproved(SavedDeletion, input)
      const already: Deleted = { deleted: false, key: doomed.key, note: "It was deleted meanwhile (not by this call)." }
      const asked = yield* Effect.result(ask(asker, "delete_task", "delete_task", input))
      if (Result.isFailure(asked)) return (yield* flow.taskRepo.get(doomed.id)) === null ? already : yield* asked.failure
      const t = yield* flow.taskRepo.get(doomed.id)
      if (t === null) return already
      const done = yield* Effect.result(deletions.delete(t.id, { deleteBranch: deleteBranch === true }, { _tag: "Agent", task_id: asker?.run.task_id ?? null }))
      if (Result.isFailure(done)) return done.failure._tag === "TaskNotFound" ? already : yield* done.failure
      return { deleted: true, key: doomed.key, title: t.title } satisfies Deleted
    })

    return { createProject, updateProject, deleteTask }
  }),
}) {
  static readonly layer = Layer.effect(Approvals, Approvals.make)

  static readonly projectsDeleted = Layer.effectDiscard(
    Effect.gen(function* () {
      const permissions = yield* Permissions
      const watching = yield* (yield* Events).watch(undefined)
      yield* watching.live.pipe(
        Stream.runForEach((e) => (e.type === "project_deleted" ? permissions.expireFor({ _tag: "Project", project: e.id }) : Effect.void)),
        Effect.forkScoped,
      )
    }),
  )
}
