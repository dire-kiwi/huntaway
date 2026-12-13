import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { AgentConfig, AgentConfigPatch, AgentModel, NewAgentConfig } from "../agentConfig.ts"
import { External, Invalid, NotFound, Unavailable } from "../errors.ts"
import { AgentConfigId, PenId, ProfileId, ProjectId, TaskId } from "../ids.ts"
import { NewPen, Pen, PenPatch } from "../pen.ts"
import { NewProfile, Profile, ProfilePatch } from "../profile.ts"
import { NewProject, Project, ProjectPatch, SystemPromptOptions, SystemPromptPreview } from "../project.ts"
import { NullStr, OptBool, OptNullStr, OptStr, StrArr } from "../schema.ts"
import { Auth } from "../session.ts"
import { Task } from "../task.ts"
import { adminRpc, ErrAll, ErrIC, ErrNC, ErrNIC, ErrNICE, ErrNIU, ErrNU, gitRpc, opRpc, readRpc, setRpc } from "./helpers.ts"

export class ProfileRpcs extends RpcGroup.make(
  readRpc("profiles.list", { success: Schema.Array(Profile) }),
  setRpc("profiles.create", { payload: { profile: NewProfile }, success: Profile, error: ErrIC }),
  setRpc("profiles.update", { payload: { id: ProfileId, patch: ProfilePatch }, success: Profile, error: ErrNIC }),
  setRpc("profiles.delete", { payload: { id: ProfileId }, error: ErrNC }),
).middleware(Auth) {}

export class ConfigRpcs extends RpcGroup.make(
  readRpc("configs.list", { success: Schema.Array(AgentConfig) }),
  setRpc("configs.create", { payload: { config: NewAgentConfig }, success: AgentConfig, error: ErrIC }),
  setRpc("configs.update", { payload: { id: AgentConfigId, patch: AgentConfigPatch }, success: AgentConfig, error: ErrNIC }),
  setRpc("configs.delete", { payload: { id: AgentConfigId }, error: ErrNC }),
  readRpc("configs.models", { payload: { id: AgentConfigId }, success: Schema.Array(AgentModel), error: ErrNU }),
).middleware(Auth) {}

export const ConfigArchive = Schema.Struct({ archive: Schema.String, files: StrArr, bytes: Schema.Int })
export interface ConfigArchive extends Schema.Schema.Type<typeof ConfigArchive> {}

export class ConfigArchiveRpcs extends RpcGroup.make(
  adminRpc("configs.exportArchive", { payload: { id: AgentConfigId }, success: ConfigArchive, error: ErrNIU }),
  adminRpc("configs.importArchive", {
    payload: { id: AgentConfigId, archive: Schema.String, overwrite: OptBool },
    success: Schema.Struct({ dir: Schema.String }),
    error: ErrAll,
  }),
).middleware(Auth) {}

export const Branch = Schema.Struct({ name: Schema.String, remote: Schema.Boolean })
export interface Branch extends Schema.Schema.Type<typeof Branch> {}

export const MergedWorktreeResult = Schema.Struct({ task_id: TaskId, number: Schema.Int, title: Schema.String, removed: Schema.Boolean, detail: Schema.String })
export interface MergedWorktreeResult extends Schema.Schema.Type<typeof MergedWorktreeResult> {}

export class ProjectRpcs extends RpcGroup.make(
  readRpc("projects.list", { payload: { profile_id: ProfileId, archived: OptBool }, success: Schema.Array(Project), error: NotFound }),
  readRpc("projects.get", { payload: { id: ProjectId }, success: Project, error: NotFound }),
  setRpc("projects.create", { payload: { project: NewProject }, success: Project, error: ErrNIC }),
  setRpc("projects.update", { payload: { id: ProjectId, patch: ProjectPatch }, success: Project, error: ErrNIC }),
  setRpc("projects.delete", { payload: { id: ProjectId }, error: ErrNC }),
  readRpc("projects.systemPrompt", { payload: { id: ProjectId, options: SystemPromptOptions }, success: SystemPromptPreview, error: NotFound }),
  readRpc("projects.branches", { payload: { id: ProjectId }, success: Schema.Array(Branch), error: NotFound }),
  gitRpc("projects.removeMergedWorktrees", { payload: { id: ProjectId }, success: Schema.Array(MergedWorktreeResult), error: NotFound }),
  gitRpc("projects.setupThread", { payload: { id: ProjectId, message: OptStr }, success: Task, error: ErrAll }),
).middleware(Auth) {}

export const GithubRepo = Schema.Struct({
  full_name: Schema.String,
  name: Schema.String,
  description: NullStr,
  private: Schema.Boolean,
  fork: Schema.Boolean,
  archived: Schema.Boolean,
  pushed_at: NullStr,
  url: NullStr,
})
export interface GithubRepo extends Schema.Schema.Type<typeof GithubRepo> {}

export const GithubRepoList = Schema.Struct({ account: NullStr, repos: Schema.Array(GithubRepo), error: NullStr })
export interface GithubRepoList extends Schema.Schema.Type<typeof GithubRepoList> {}

export const GithubAccount = Schema.Struct({ account: Schema.String, host: Schema.String, login: Schema.String, active: Schema.Boolean, ok: Schema.Boolean })
export interface GithubAccount extends Schema.Schema.Type<typeof GithubAccount> {}

export const GithubAccounts = Schema.Struct({ accounts: Schema.Array(GithubAccount), error: NullStr })
export interface GithubAccounts extends Schema.Schema.Type<typeof GithubAccounts> {}

export const CreatedRepo = Schema.Struct({ full_name: Schema.String, pushed: Schema.Boolean, push_error: NullStr })
export interface CreatedRepo extends Schema.Schema.Type<typeof CreatedRepo> {}

export const CloneProject = Schema.Struct({ profile_id: ProfileId, repo: Schema.String, repo_path: OptNullStr, name: OptNullStr, key: OptNullStr })
export interface CloneProject extends Schema.Schema.Type<typeof CloneProject> {}

export const NewGithubProject = Schema.Struct({
  profile_id: ProfileId,
  repo_path: Schema.String,
  name: OptNullStr,
  key: OptNullStr,
  repo_name: OptNullStr,
  owner: OptNullStr,
  visibility: Schema.Literals(["public", "private"]),
})
export interface NewGithubProject extends Schema.Schema.Type<typeof NewGithubProject> {}

export class GithubRepoRpcs extends RpcGroup.make(
  readRpc("profiles.githubAccounts", { success: GithubAccounts }),
  readRpc("profiles.githubRepos", { payload: { account: OptNullStr, q: OptNullStr }, success: GithubRepoList, error: Invalid }),
  setRpc("projects.clone", { payload: { clone: CloneProject }, success: Project, error: ErrNICE }),
  setRpc("projects.createOnGithub", {
    payload: { project: NewGithubProject },
    success: Schema.Struct({ project: Project, github: CreatedRepo }),
    error: ErrNICE,
  }),
).middleware(Auth) {}

export const AsanaTask = Schema.Struct({
  gid: Schema.String,
  name: Schema.String,
  url: Schema.String,
  completed: Schema.Boolean,
  notes: Schema.String,
  assignee: NullStr,
  projects: StrArr,
  workspace: NullStr,
})
export interface AsanaTask extends Schema.Schema.Type<typeof AsanaTask> {}

export class AsanaRpcs extends RpcGroup.make(
  readRpc("profiles.asanaTasks", {
    payload: { profile_id: ProfileId, q: Schema.String },
    success: Schema.Array(AsanaTask),
    error: Schema.Union([NotFound, Unavailable, External]),
  }),
).middleware(Auth) {}

export class PenRpcs extends RpcGroup.make(
  readRpc("pens.list", { payload: { profile_id: ProfileId }, success: Schema.Array(Pen), error: NotFound }),
  opRpc("pens.create", { payload: { pen: NewPen }, success: Pen, error: ErrNIC }),
  opRpc("pens.update", { payload: { id: PenId, patch: PenPatch }, success: Pen, error: ErrNIC }),
  opRpc("pens.delete", { payload: { id: PenId }, error: NotFound }),
  opRpc("pens.thread", { payload: { profile_id: ProfileId }, success: Task, error: NotFound }),
  opRpc("pens.penThread", { payload: { id: PenId }, success: Task, error: NotFound }),
).middleware(Auth) {}
