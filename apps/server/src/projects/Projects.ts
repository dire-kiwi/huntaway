import { Context, type Duration, Effect, FileSystem, Layer, Option, Path, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Invalid, Project, ProjectId } from "@huntaway/contracts"
import type { Conflict, NewProject, ProfileId, ProjectPatch, Timestamp } from "@huntaway/contracts"
import { Changes } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { blank, checkConfigIds, checkGithubAccount, ifGiven, refuseWhileRunning, reviewersValue } from "../profiles/checks.ts"
import { removeUnusedDir } from "../profiles/dataFolders.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { expandTilde } from "../settings/Folders.ts"
import { checkFileList, checkGroupName, checkName, checkPreviewUrl, checkReviewRounds, tidyStatusScripts } from "./checks.ts"
import { checkKey, formerKeysAfter, newProjectKey, normalizeKey } from "./keys.ts"
import { ProjectRepo } from "./ProjectRepo.ts"
import type { ProjectColumns } from "./ProjectRepo.ts"

const script = (v: string | null | undefined) => (v === undefined ? undefined : (v ?? ""))
const text = (v: string | null | undefined) => (v === undefined ? undefined : blank(v))

export class ProjectNotFound extends Schema.TaggedError<ProjectNotFound, { readonly brand: unique symbol }>()("ProjectNotFound", { id: Schema.String }) {}

export interface Relocated {
  readonly repo_path: string
  readonly worktrees_root: string | null
  readonly scratch_path: string | null
  readonly repo_root: string
}

export const isHistory = (fingerprint: string | null): fingerprint is string => fingerprint !== null && fingerprint !== "" && fingerprint !== "git"

class Previewed extends Schema.TaggedError<Previewed, { readonly brand: unique symbol }>()("Previewed", { after: Project }) {}
interface GitFacts {
  readonly is_git: boolean
  readonly has_commits: boolean
}
type Writing = "update" | "preview" | "relocated"

export const UNREADY_SWEEP = "3 seconds"
export const GIT_SWEEP = "5 minutes"

export class Projects extends Context.Service<Projects>()("huntaway-server/projects/Projects", {
  make: Effect.gen(function* () {
    const repo = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const configs = yield* AgentConfigRepo
    const db = yield* Db
    const events = yield* Events
    const changes = yield* Changes
    const locks = yield* KeyedLock
    const proc = yield* Proc
    const dataDir = yield* DataDir
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const random = yield* SecureRandom.SecureRandom

    const getProject = (id: ProjectId) =>
      Effect.flatMap(repo.get(id), Option.match({ onNone: () => Effect.fail(new ProjectNotFound({ id })), onSome: Effect.succeed }))
    const requireProfile = (id: ProfileId) =>
      Effect.flatMap(profiles.get(id), Option.match({ onNone: () => Effect.fail(new ProfileNotFound({ id })), onSome: Effect.succeed }))
    const configIds = Effect.map(configs.list, (list) => new Set<string>(list.map((c) => c.id)))
    const git = (dir: string, args: ReadonlyArray<string>) =>
      proc.run("git", ["-C", dir, ...args], { timeout: "20 seconds" }).pipe(Effect.orElseSucceed(() => ({ code: -1, stdout: "", stderr: "" })))
    const isDir = (p: string) =>
      fs.stat(p).pipe(
        Effect.map((i) => i.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )
    const exists = (p: string) => fs.exists(p).pipe(Effect.orElseSucceed(() => false))
    const canonical = (p: string) => fs.realPath(p).pipe(Effect.orElseSucceed(() => path.resolve(p)))

    const gitFacts = (dir: string): Effect.Effect<GitFacts> =>
      Effect.gen(function* () {
        if (!(yield* exists(path.join(dir, ".git")))) return { is_git: false, has_commits: false }
        return { is_git: true, has_commits: (yield* git(dir, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])).code === 0 }
      })

    const fingerprint = (dir: string, facts?: GitFacts) =>
      Effect.gen(function* () {
        if (!(facts ?? (yield* gitFacts(dir))).is_git) return ""
        const roots = yield* git(dir, ["rev-list", "--max-parents=0", "HEAD"])
        const list = roots.stdout.split(/\s+/).filter((r) => r !== "")
        return roots.code === 0 && list.length > 0 ? list.toSorted().join(" ") : "git"
      })

    const checkBaseBranch = (v: string | null | undefined) =>
      Effect.gen(function* () {
        const name = blank(v)
        if (name === null) return null
        const ok = !name.includes("@{") && (yield* proc.run("git", ["check-ref-format", "--branch", name], { cwd: "/" }).pipe(Effect.orDie)).code === 0
        if (!ok) return yield* new Invalid({ field: "base_branch", reason: `base_branch "${name}" isn't a valid branch name` })
        return name
      })

    const initRepository = (dir: string, name: string, branch: string) =>
      Effect.gen(function* () {
        const step = (args: ReadonlyArray<string>) =>
          Effect.flatMap(git(dir, args), (out) =>
            out.code === 0 ? Effect.void : Effect.fail(`git ${args.join(" ")}: ${out.stderr.trim() || `exit ${out.code}`}`),
          )
        yield* step(["init", "-q", "-b", branch])
        yield* fs.writeFileString(path.join(dir, "README.md"), `# ${name}\n`).pipe(Effect.mapError((e) => `writing README.md: ${e.message}`))
        yield* step(["add", "README.md"])
        const unset = (k: string) => Effect.map(git(dir, ["config", k]), (out) => out.code !== 0 || out.stdout.trim() === "")
        const identity = [
          ...((yield* unset("user.name")) ? ["-c", "user.name=Huntaway"] : []),
          ...((yield* unset("user.email")) ? ["-c", "user.email=huntaway@localhost"] : []),
        ]
        yield* step([...identity, "commit", "-q", "-m", "Initial commit"])
      }).pipe(Effect.catch((why) => Effect.logWarning(`couldn't make ${dir} a git repository: ${why}`)))

    const newId = Effect.map(random.uuidV4(), (id) => ProjectId.make(id)).pipe(Effect.orDie)

    const list = Effect.fn("Projects.list")(function* (profileId: ProfileId, archived: boolean) {
      yield* requireProfile(profileId)
      return (yield* repo.list(profileId)).filter((p) => (p.archived_at !== null) === archived)
    })

    const create = Effect.fn("Projects.create")(function* (input: NewProject) {
      yield* requireProfile(input.profile_id)
      let repoPath = expandTilde(input.repo_path, config.home)
      if (repoPath === "") return yield* new Invalid({ field: "repo_path", reason: "repo_path is required" })
      const asked = yield* checkBaseBranch(input.base_branch)
      const made = !(yield* exists(repoPath))
      if (made) {
        if (!path.isAbsolute(repoPath)) return yield* new Invalid({ field: "repo_path", reason: `${repoPath} does not exist` })
        yield* fs
          .makeDirectory(repoPath, { recursive: true })
          .pipe(Effect.mapError((e) => new Invalid({ field: "repo_path", reason: `creating ${repoPath}: ${e.message}` })))
      }
      if (!(yield* isDir(repoPath))) return yield* new Invalid({ field: "repo_path", reason: `${repoPath} is not a directory` })
      repoPath = yield* canonical(repoPath)
      const name = blank(input.name) ?? (path.basename(repoPath) || "Project")
      if (made) yield* initRepository(repoPath, name, asked ?? "main")
      const facts = yield* gitFacts(repoPath)
      const current = yield* git(repoPath, ["symbolic-ref", "--short", "HEAD"])
      const baseBranch = asked ?? (current.code === 0 && current.stdout.trim() !== "" ? current.stdout.trim() : null)
      const repoRoot = yield* fingerprint(repoPath, facts)
      const id = yield* newId
      const scratch = path.join(dataDir.projectDir(id), "scratch")
      const worktrees = path.join(dataDir.projectDir(id), "worktrees")
      yield* fs.makeDirectory(scratch, { recursive: true }).pipe(Effect.orDie)
      return yield* db.tx(
        Effect.gen(function* () {
          const others = yield* repo.list(input.profile_id)
          const given = blank(input.key)
          const key = given === null ? newProjectKey(others, name) : yield* checkKey(others, null, normalizeKey(given))
          yield* repo.insert(id, yield* nowTimestamp, {
            profile_id: input.profile_id,
            name,
            key,
            repo_path: repoPath,
            scratch_path: scratch,
            worktrees_root: worktrees,
            base_branch: baseBranch,
            use_worktrees: input.use_worktrees ?? true,
            is_git: facts.is_git,
            has_commits: facts.has_commits,
            repo_root: repoRoot,
            watch_pull_requests: "failures",
          })
          const project = yield* getProject(id).pipe(Effect.orDie)
          yield* events.emit({ type: "project", project })
          return project
        }),
      )
    })

    const checkOutside = (before: Project, patch: ProjectPatch, how: Writing) =>
      Effect.gen(function* () {
        const columns: { base_branch?: string | null; worktrees_root?: string; repo_path?: string } = {}
        if (patch.move_repo === true || (patch.repo_path !== undefined && expandTilde(patch.repo_path, config.home) !== before.repo_path)) {
          if (how !== "preview") return yield* new Invalid({ field: "repo_path", reason: "a project's folder is changed by relocating it" })
          if (patch.repo_path !== undefined) columns.repo_path = expandTilde(patch.repo_path, config.home)
        }
        if (patch.base_branch !== undefined) columns.base_branch = yield* checkBaseBranch(patch.base_branch)
        if (patch.worktrees_root !== undefined) {
          const given = patch.worktrees_root.trim()
          if (given === "") return yield* new Invalid({ field: "worktrees_root", reason: "worktrees_root can't be empty" })
          const root = expandTilde(given, config.home)
          if (!path.isAbsolute(root))
            return yield* new Invalid({ field: "worktrees_root", reason: "worktrees_root must be an absolute path, or start with ~/" })
          if ((yield* canonical(root)) === (yield* canonical(before.repo_path)))
            return yield* new Invalid({ field: "worktrees_root", reason: "worktrees_root can't be the repository folder: give it a folder of its own" })
          columns.worktrees_root = root
        }
        return columns
      })

    const write = (id: ProjectId, patch: ProjectPatch, keep: boolean, relocated?: Relocated) =>
      Effect.gen(function* () {
        const outside = yield* checkOutside(yield* getProject(id), patch, relocated !== undefined ? "relocated" : keep ? "update" : "preview")
        const facts = yield* gitFacts(relocated?.repo_path ?? (yield* getProject(id)).repo_path)
        return yield* db.tx(
          Effect.gen(function* () {
            const before = yield* getProject(id)
            const profile = yield* profiles.get(before.profile_id)
            const saved = [
              ...before.reviewers,
              ...before.summarizers,
              ...Option.match(profile, { onNone: () => [], onSome: (p) => [...p.reviewers, ...p.summarizers] }),
            ]
            const known = yield* configIds
            const reviewers = { saved, configs: known, defaultsToo: false }
            const key = yield* ifGiven(patch.key, (k) => {
              const wanted = normalizeKey(k)
              return wanted === before.key ? Effect.succeed(wanted) : Effect.flatMap(repo.list(before.profile_id), (others) => checkKey(others, id, wanted))
            })
            let archivedAt: Timestamp | null | undefined
            if (patch.archived === true && before.archived_at === null) {
              yield* refuseWhileRunning(
                yield* repo.running(id),
                (n) => `${n} of the project's agents ${n === 1 ? "is" : "are"} running; stop ${n === 1 ? "it" : "them"} before archiving it`,
              )
              archivedAt = yield* nowTimestamp
            } else if (patch.archived === false) archivedAt = null
            const columns: ProjectColumns = {
              name: yield* ifGiven(patch.name, checkName),
              key,
              former_keys: key === undefined || key === before.key ? undefined : formerKeysAfter(before, key),
              base_branch: outside.base_branch,
              worktrees_root: outside.worktrees_root,
              setup_script: script(patch.setup_script),
              teardown_script: script(patch.teardown_script),
              status_script: script(patch.status_script),
              status_scripts: patch.status_scripts === undefined ? undefined : tidyStatusScripts(patch.status_scripts),
              use_worktrees: patch.use_worktrees,
              permission_mode: patch.permission_mode,
              model: text(patch.model),
              output_style: text(patch.output_style),
              unlimited_agent_messages: patch.unlimited_agent_messages,
              auto_review: patch.auto_review,
              review_rounds: yield* ifGiven(patch.review_rounds, checkReviewRounds),
              reviewers: yield* ifGiven(patch.reviewers, (v) => reviewersValue(v, { ...reviewers, summarizers: false })),
              auto_summary: patch.auto_summary,
              summarizers: yield* ifGiven(patch.summarizers, (v) => reviewersValue(v, { ...reviewers, summarizers: true })),
              claude_config_ids: yield* ifGiven(patch.claude_config_ids, (v) =>
                v === null ? Effect.succeed(null) : Effect.map(checkConfigIds(v, known), (ids) => (ids.length === 0 ? null : ids)),
              ),
              start_prompt: text(patch.start_prompt),
              review_prompt: text(patch.review_prompt),
              merge_prompt: text(patch.merge_prompt),
              group_name: yield* ifGiven(patch.group_name, checkGroupName),
              archived_at: archivedAt,
              merge_approval: patch.merge_approval,
              require_pr_approval: patch.require_pr_approval,
              github_account: yield* ifGiven(patch.github_account, checkGithubAccount),
              done_when_merged: patch.done_when_merged,
              use_workflows: patch.use_workflows,
              pull_requests: patch.pull_requests,
              watch_pull_requests: patch.watch_pull_requests,
              pr_preview_url: yield* ifGiven(patch.pr_preview_url, checkPreviewUrl),
              copy_files: yield* ifGiven(patch.copy_files, (v) => checkFileList("copy_files", v)),
              link_folders: yield* ifGiven(patch.link_folders, (v) => checkFileList("link_folders", v)),
              is_git: facts.is_git,
              has_commits: facts.has_commits,
              repo_path: outside.repo_path,
              ...(relocated === undefined
                ? {}
                : {
                    repo_path: relocated.repo_path,
                    repo_root: relocated.repo_root,
                    ...(relocated.scratch_path === null ? {} : { scratch_path: relocated.scratch_path }),
                    ...(relocated.worktrees_root === null || outside.worktrees_root !== undefined ? {} : { worktrees_root: relocated.worktrees_root }),
                  }),
            }
            yield* repo.update(id, columns)
            const project = yield* getProject(id)
            yield* events.emit({ type: "project", project })
            if (!keep) return yield* new Previewed({ after: project })
            return project
          }),
        )
      }).pipe(Effect.catchTag("Previewed", (e) => Effect.succeed(e.after)))

    const update = Effect.fn("Projects.update")(function* (id: ProjectId, patch: ProjectPatch) {
      return yield* locks.withLock(["project", id])(
        Effect.gen(function* () {
          const before = yield* getProject(id)
          const after = yield* write(id, patch, true)
          if (after.pr_preview_url !== before.pr_preview_url || (after.use_workflows && !before.use_workflows))
            yield* changes.offer({ _tag: "ProjectChanged", before, after })
          return after
        }),
      )
    })

    const preview = Effect.fn("Projects.preview")(function* (id: ProjectId, patch: ProjectPatch) {
      return yield* write(id, patch, false)
    })

    const remove = Effect.fn("Projects.delete")(function* (id: ProjectId) {
      yield* locks.withLock(["project", id])(
        db.tx(
          Effect.gen(function* () {
            yield* getProject(id)
            yield* refuseWhileRunning(yield* repo.running(id), (n) => `${n} of the project's agents ${n === 1 ? "is" : "are"} running; stop them first`)
            yield* repo.delete(id)
            yield* events.emit({ type: "project_deleted", id })
          }),
        ),
      )
      yield* removeUnusedDir(fs, dataDir.projectDir(id), yield* profiles.usedPaths, "project")
    })

    const refreshGit = Effect.fn("Projects.refreshGit")(function* (id: ProjectId) {
      return yield* locks.withLock(["project", id])(
        Effect.gen(function* () {
          const facts = yield* gitFacts((yield* getProject(id)).repo_path)
          return yield* db.tx(
            Effect.gen(function* () {
              const before = yield* getProject(id)
              if (before.is_git === facts.is_git && before.has_commits === facts.has_commits) return before
              yield* repo.update(id, facts)
              const project = yield* getProject(id)
              yield* events.emit({ type: "project", project })
              return project
            }),
          )
        }),
      )
    })

    const refreshGits = Effect.fn("Projects.refreshGits")(function* (which: "all" | "unready") {
      const ids = which === "all" ? (yield* repo.folders).map((p) => p.id) : yield* repo.unready
      yield* Effect.forEach(ids, (id) => Effect.ignore(refreshGit(id)), { concurrency: 1, discard: true })
    })

    const relocate = <E>(
      id: ProjectId,
      patch: ProjectPatch,
      move: (before: Project) => Effect.Effect<Relocated, E>,
    ): Effect.Effect<Project, ProjectNotFound | Invalid | Conflict | E> =>
      locks
        .withLock(["project", id])(
          Effect.gen(function* () {
            const before = yield* getProject(id)
            const { repo_path: _path, move_repo: _move, ...rest } = patch
            yield* write(id, rest, false)
            const after = yield* Effect.uninterruptible(
              Effect.flatMap(move(before), (moved) =>
                write(id, rest, true, moved).pipe(
                  Effect.tapError(() =>
                    db
                      .tx(
                        Effect.gen(function* () {
                          yield* repo.update(id, {
                            repo_path: moved.repo_path,
                            repo_root: moved.repo_root,
                            ...(moved.scratch_path === null ? {} : { scratch_path: moved.scratch_path }),
                            ...(moved.worktrees_root === null ? {} : { worktrees_root: moved.worktrees_root }),
                          })
                          yield* events.emit({ type: "project", project: yield* getProject(id) })
                        }),
                      )
                      .pipe(Effect.ignore),
                  ),
                ),
              ),
            )
            if (after.pr_preview_url !== before.pr_preview_url) yield* changes.offer({ _tag: "ProjectChanged", before, after })
            return after
          }),
        )
        .pipe(Effect.withSpan("Projects.relocate"))

    const recordAt = (id: ProjectId, repoPath: string, root: string | null) =>
      Effect.gen(function* () {
        if (isHistory(root) || !(yield* isDir(repoPath))) return
        const now = yield* fingerprint(repoPath)
        if (now !== root) yield* repo.recordRoot(id, repoPath, now)
      })

    const recordFingerprint = Effect.fn("Projects.recordFingerprint")(function* (id: ProjectId) {
      const p = Option.getOrNull(yield* repo.get(id))
      if (p !== null) yield* recordAt(id, p.repo_path, yield* repo.repoRoot(id))
    })

    const recordFingerprints = Effect.gen(function* () {
      for (const p of yield* repo.unrecorded) yield* recordAt(p.id, p.repo_path, p.repo_root)
    }).pipe(Effect.withSpan("Projects.recordFingerprints"))

    return {
      list,
      get: getProject,
      create,
      update,
      preview,
      delete: remove,
      refreshGit,
      refreshGits,
      relocate,
      fingerprint: (dir: string) => fingerprint(dir),
      repoRoot: repo.repoRoot,
      recordFingerprint,
      recordFingerprints,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly recorder = Layer.effectDiscard(
    Effect.gen(function* () {
      const projects = yield* Projects
      yield* projects.recordFingerprints.pipe(
        Effect.catchCause((cause) => Effect.logWarning("recording the projects' repositories", cause)),
        Effect.andThen(Effect.sleep("1 hour")),
        Effect.forever,
        Effect.forkScoped,
      )
    }),
  )

  static readonly gitSweeper = Layer.effectDiscard(
    Effect.gen(function* () {
      const projects = yield* Projects
      const sweep = (which: "all" | "unready", every: Duration.Input) =>
        projects.refreshGits(which).pipe(
          Effect.catchCause((cause) => Effect.logWarning("refreshing the projects' git facts", cause)),
          Effect.repeat(Schedule.spaced(every)),
          Effect.forkScoped,
        )
      yield* sweep("unready", UNREADY_SWEEP)
      yield* sweep("all", GIT_SWEEP)
    }),
  )
}
