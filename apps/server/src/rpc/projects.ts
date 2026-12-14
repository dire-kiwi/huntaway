import { Effect, Layer } from "effect"
import {
  AgentToolsRpcs,
  ApprovalRulesRpcs,
  AsanaRpcs,
  ConfigArchiveRpcs,
  ConfigRpcs,
  Conflict,
  External,
  GithubRepoRpcs,
  Invalid,
  NotFound,
  PenRpcs,
  ProfileRpcs,
  ProjectRpcs,
  Unavailable,
} from "@huntaway/contracts"
import { AcpQueries } from "../agents/AcpQueries.ts"
import { AgentTools } from "../agents/AgentTools.ts"
import type * as Tool from "../agents/AgentTools.ts"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { CodexQueries } from "../agents/CodexQueries.ts"
import { Prompts } from "../agents/Prompts.ts"
import { Relocation } from "../git/Relocation.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { GithubRepos } from "../github/GithubRepos.ts"
import type { GithubFailed } from "../github/GithubRepos.ts"
import { Actor } from "../platform/Changes.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { checkGithubAccount } from "../profiles/checks.ts"
import { ConfigArchives } from "../profiles/ConfigArchives.ts"
import type { ArchiveUnavailable } from "../profiles/ConfigArchives.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { SetupThread } from "../runs/SetupThread.ts"
import { Pens } from "../tasks/Pens.ts"
import { configNotFound, notFound, profileNotFound, projectNotFound, sendRefused, taskNotFound } from "./errors.ts"

export const ProjectHandlers = ProjectRpcs.toLayer(
  Effect.gen(function* () {
    const projects = yield* Projects
    const base = yield* TaskBase
    const worktrees = yield* Worktrees
    const setupThread = yield* SetupThread
    const relocation = yield* Relocation
    const prompts = yield* Prompts
    return ProjectRpcs.of({
      "projects.list": ({ profile_id, archived }) => projects.list(profile_id, archived ?? false).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
      "projects.get": ({ id }) => projects.refreshGit(id).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "projects.create": ({ project }) => projects.create(project).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
      "projects.update": ({ id, patch }) => relocation.update(id, patch).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "projects.delete": ({ id }) => worktrees.deleteProject(id).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "projects.systemPrompt": ({ id, options }) => prompts.preview(id, options).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "projects.branches": ({ id }) =>
        projects.get(id).pipe(
          Effect.flatMap((p) => base.branches(p.repo_path)),
          Effect.catchTag("ProjectNotFound", projectNotFound),
        ),
      "projects.removeMergedWorktrees": ({ id }) => worktrees.removeMerged(id).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "projects.setupThread": ({ id, message }) =>
        setupThread
          .start(id, message ?? "")
          .pipe(Effect.catchTags({ ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound, TaskNotFound: taskNotFound, SendRefused: sendRefused })),
    })
  }),
)

const archiveUnavailable = (e: ArchiveUnavailable) => Effect.fail(new Unavailable({ what: "tar", reason: e.reason }))
const github = (e: GithubFailed) => Effect.fail(new External({ service: "GitHub", reason: e.message }))
const ToolNotFound = (e: Tool.ToolNotFound) => Effect.fail(new NotFound({ what: e.what, id: e.id }))
const ToolInvalid = (e: Tool.ToolInvalid) => Effect.fail(new Invalid({ field: e.field, reason: e.reason }))
const ToolConflict = (e: Tool.ToolConflict) => Effect.fail(new Conflict({ reason: "duplicate_name", detail: e.detail }))
const SourceFailed = (e: Tool.SourceFailed) => Effect.fail(new External({ service: "git", reason: e.reason }))
const penNotFound = notFound("pen")

const WorkspaceExtras = ProfileRpcs.merge(ConfigRpcs, ConfigArchiveRpcs, AsanaRpcs, GithubRepoRpcs, AgentToolsRpcs, ApprovalRulesRpcs, PenRpcs)
export const AllProjectHandlers = Layer.merge(
  ProjectHandlers,
  WorkspaceExtras.toLayer(
    Effect.gen(function* () {
      const profiles = yield* Profiles
      const worktrees = yield* Worktrees
      const configs = yield* AgentConfigs
      const codex = yield* CodexQueries
      const acp = yield* AcpQueries
      const archives = yield* ConfigArchives
      const repos = yield* GithubRepos
      const tools = yield* AgentTools
      const rules = yield* ApprovalRules
      const pens = yield* Pens
      const archiveErrs = { AgentConfigNotFound: configNotFound, ArchiveUnavailable: archiveUnavailable }
      const ghErrs = { ProfileNotFound: profileNotFound, GithubFailed: github }
      return WorkspaceExtras.of({
        "profiles.list": () => profiles.list,
        "profiles.create": ({ profile }) => profiles.create(profile),
        "profiles.update": ({ id, patch }) => profiles.update(id, patch).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "profiles.delete": ({ id }) => worktrees.deleteProfile(id).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "configs.list": () => configs.list,
        "configs.create": ({ config }) => configs.create(config),
        "configs.update": ({ id, patch }) => configs.update(id, patch).pipe(Effect.catchTag("AgentConfigNotFound", configNotFound)),
        "configs.delete": ({ id }) => configs.delete(id).pipe(Effect.catchTag("AgentConfigNotFound", configNotFound)),
        "configs.models": ({ id }) =>
          acp.configModels(id).pipe(
            Effect.filterOrElse(
              (listed) => listed !== null,
              () => codex.configModels(id),
            ),
            Effect.catchTags({
              AgentConfigNotFound: configNotFound,
              CodexUnavailable: (e) => Effect.fail(new Unavailable({ what: "Codex", reason: `couldn't list Codex models: ${e.reason}` })),
              AcpUnavailable: (e) => Effect.fail(new Unavailable({ what: "ACP agent", reason: `couldn't list the agent's models: ${e.reason}` })),
            }),
          ),
        "configs.exportArchive": ({ id }) => archives.exportArchive(id).pipe(Effect.catchTags(archiveErrs)),
        "configs.importArchive": ({ id, archive, overwrite }) => archives.importArchive(id, archive, overwrite ?? false).pipe(Effect.catchTags(archiveErrs)),
        "profiles.asanaTasks": ({ profile_id, q }) =>
          profiles.asanaTasks(profile_id, q).pipe(
            Effect.catchTags({
              ProfileNotFound: profileNotFound,
              AsanaOff: (e) => Effect.fail(new Unavailable({ what: "asana", reason: e.reason })),
              AsanaFailed: (e) => Effect.fail(new External({ service: "Asana", reason: e.message })),
            }),
          ),
        "profiles.githubAccounts": () => repos.accounts,
        "profiles.githubRepos": ({ account, q }) => Effect.flatMap(checkGithubAccount(account ?? null), (a) => repos.list(a, q ?? null)),
        "projects.clone": ({ clone }) => repos.cloneProject(clone).pipe(Effect.catchTags(ghErrs)),
        "projects.createOnGithub": ({ project }) => repos.createProject(project).pipe(Effect.catchTags(ghErrs)),
        "agentTools.get": () => tools.global,
        "agentTools.project": ({ project_id }) => tools.project(project_id).pipe(Effect.catchTags({ ToolNotFound })),
        "agentTools.updateProject": ({ project_id, patch }) => tools.updateProject(project_id, patch).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid })),
        "agentTools.setSwitch": (input) => tools.setSwitch(input).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid })),
        "agentTools.addSource": (input) => tools.addSource(input).pipe(Effect.catchTags({ ToolInvalid, ToolConflict, SourceFailed })),
        "agentTools.updateSource": ({ id }) => tools.updateSource(id).pipe(Effect.catchTags({ ToolNotFound, SourceFailed })),
        "agentTools.removeSource": ({ id }) => tools.removeSource(id).pipe(Effect.catchTags({ ToolNotFound })),
        "agentTools.addSkill": ({ project_id, skill }) => tools.addSkill(project_id, skill).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid, ToolConflict })),
        "agentTools.updateSkill": ({ project_id, id, skill }) =>
          tools.updateSkill(project_id, id, skill).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid, ToolConflict })),
        "agentTools.removeSkill": ({ project_id, id }) => tools.removeSkill(project_id, id).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid })),
        "agentTools.addServer": ({ project_id, server }) =>
          tools.addServer(project_id, server).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid, ToolConflict })),
        "agentTools.updateServer": ({ project_id, id, server }) =>
          tools.updateServer(project_id, id, server).pipe(Effect.catchTags({ ToolNotFound, ToolInvalid, ToolConflict })),
        "agentTools.removeServer": ({ project_id, id }) => tools.removeServer(project_id, id).pipe(Effect.catchTags({ ToolNotFound })),
        "approvalRules.get": ({ profile_id }) => rules.get(profile_id).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "approvalRules.set": ({ profile_id, update }) => rules.set(profile_id, update).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "approvalRules.log": ({ profile_id, limit }) => rules.log({ profile_id, limit }).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "pens.list": ({ profile_id }) => pens.list(profile_id).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "pens.create": ({ pen }) => pens.create(pen).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "pens.update": ({ id, patch }) => pens.update(id, patch).pipe(Effect.catchTag("PenNotFound", penNotFound)),
        "pens.delete": ({ id }) => pens.delete(id, Actor.user).pipe(Effect.asVoid, Effect.catchTags({ PenNotFound: penNotFound, Conflict: Effect.die })),
        "pens.thread": ({ profile_id }) => pens.thread(profile_id).pipe(Effect.catchTag("ProfileNotFound", profileNotFound)),
        "pens.penThread": ({ id }) => pens.penThread(id).pipe(Effect.catchTag("PenNotFound", penNotFound)),
      })
    }),
  ),
)
