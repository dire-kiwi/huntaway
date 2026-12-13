import { Effect } from "effect"
import type { Tool } from "effect/ai"
import { AgentConfigId, EXPERIMENTS, LinkId } from "@huntaway/contracts"
import type { AgentToolSwitch, ApprovalRulesUpdate, HostSettingsPatch, McpServerInput, ProfilePatch, Reviewer, SkillInput } from "@huntaway/contracts"
import { SETTINGS_TOOLS } from "@huntaway/shared"
import { AgentTools } from "../../agents/AgentTools.ts"
import type { ToolConflict, ToolInvalid, ToolNotFound } from "../../agents/AgentTools.ts"
import { ApprovalRules } from "../../agents/ApprovalRules.ts"
import { DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START } from "../../prompts/projectDefaults.ts"
import { Approvals } from "../../permissions/Approvals.ts"
import { AgentConfigs } from "../../profiles/AgentConfigs.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { ProjectRepo } from "../../projects/ProjectRepo.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { McpHooks } from "../McpHooks.ts"
import { McpServers } from "../McpServers.ts"
import type { RegisteredTool } from "../McpServers.ts"
import { makeReach } from "../resolve.ts"
import { annotation, ForPlanning, ownThread, SETTINGS_SERVER, ToolError } from "../tool.ts"
import type { LocalCaller } from "../tool.ts"
import { asker, boardTool, given, told } from "./common.ts"
import type { BoardToolOptions, JsonObject, ServiceError } from "./common.ts"
import { CreateProject, PROJECT_NULLABLE, projectJson, projectPatch, projectSettingsJson, UpdateProject } from "./projects.ts"
import {
  AddMcpServer,
  AddSkill,
  GetAgentTools,
  GetApprovalRules,
  GetHostSettings,
  ListProfiles,
  RemoveMcpServer,
  RemoveSkill,
  SetAgentToolSwitch,
  SetApprovalRules,
  SettingsGetProject,
  SettingsListProjects,
  UpdateHostSettings,
  UpdateMcpServer,
  UpdateProfile,
  UpdateProjectAgentTools,
  UpdateSkill,
} from "./settingsDefs.ts"

// HE-164: The dedicated `settings` MCP server, served only to the profile's assistant (for its dedicated settings
// subagent). Manages global host settings, profile settings, approval rules, per-project settings, and global or
// per-project skills and MCP servers. Security-sensitive writes ask the user to approve first.

export const ASSISTANT_ONLY_SETTINGS =
  "The settings MCP server is only available to the profile's assistant. Ask the assistant for any Huntaway config changes."

const RISKY_HOST_FIELDS: ReadonlySet<string> = new Set(["default_permission_mode", "terminal_tools", "public_url", "socks_proxy", "role"])
const RISKY_PROFILE_FIELDS: ReadonlySet<string> = new Set([
  "agent_access",
  "github_account",
  "claude_config_ids",
  "assistant_host",
  "assistant_config_id",
  "threads_config_id",
  "clone_dir",
])
const PROFILE_NULLABLE: ReadonlySet<string> = new Set(["reviewers", "summarizers"])

type SettingsServiceError = ServiceError | ToolNotFound | ToolInvalid | ToolConflict

const settingsError = (e: SettingsServiceError): ToolError => {
  if (e._tag === "ToolNotFound") return ToolError.notFound(`${e.what} ${e.id}`)
  if (e._tag === "ToolInvalid") return ToolError.other(e.reason)
  if (e._tag === "ToolConflict") return ToolError.other(e.detail)
  return told(Effect.fail(e)).pipe(() => ToolError.other("settings error"))
}

const mapSettingsError = <A, R>(self: Effect.Effect<A, SettingsServiceError, R>): Effect.Effect<A, ToolError, R> =>
  self.pipe(
    Effect.catch((e) =>
      e._tag === "ToolNotFound" || e._tag === "ToolInvalid" || e._tag === "ToolConflict" ? Effect.fail(settingsError(e)) : told(Effect.fail(e)),
    ),
  )

interface HandledConfig {
  readonly parameters: Parameters<typeof boardTool>[0]["parametersSchema"]
  readonly success: Parameters<typeof boardTool>[0]["successSchema"]
  readonly failure: Parameters<typeof boardTool>[0]["failureSchema"]
  readonly failureMode: Parameters<typeof boardTool>[0]["failureMode"]
}

const isAssistant = (caller: LocalCaller): boolean => caller.task.kind === "task" && caller.task.task_type === "assistant"

/** Registers a `settings` server tool, enforcing local assistant caller and plan-mode read-only guard. */
const settingsTool = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (params: Tool.Parameters<Tool.Tool<string, Config, unknown>>, caller: LocalCaller) => Effect.Effect<unknown, ToolError>,
  options: BoardToolOptions = {},
): RegisteredTool =>
  boardTool(
    tool,
    (params, caller) =>
      Effect.gen(function* () {
        const local = yield* ownThread(caller, tool.name)
        if (!isAssistant(local)) return yield* ToolError.other(ASSISTANT_ONLY_SETTINGS)
        if (local.mode === "plan" && !annotation(tool, ForPlanning)) {
          return yield* ToolError.other(`${tool.name} isn't available in plan mode: until the user approves your plan, you can only inspect settings.`)
        }
        return yield* handle(params, local)
      }),
    options,
  )

const toReviewer = (r: {
  readonly claude_config_id?: string
  readonly model?: string
  readonly effort?: string
  readonly name?: string
  readonly skills?: ReadonlyArray<string>
  readonly prompt?: string
}): Reviewer => ({
  claude_config_id: r.claude_config_id === undefined ? null : AgentConfigId.make(r.claude_config_id),
  model: r.model ?? null,
  effort: r.effort ?? null,
  ...(r.name === undefined ? {} : { name: r.name }),
  ...(r.skills === undefined ? {} : { skills: r.skills }),
  ...(r.prompt === undefined ? {} : { prompt: r.prompt }),
})

const rank = (r: RegisteredTool) => {
  const i = SETTINGS_TOOLS.indexOf(r.tool.name)
  return i === -1 ? SETTINGS_TOOLS.length : i
}

/** The `settings` server's tools and handlers. */
export const settingsTools = Effect.gen(function* () {
  const reach = yield* makeReach
  const hostSettings = yield* HostSettings
  const profiles = yield* Profiles
  const configs = yield* AgentConfigs
  const projects = yield* ProjectRepo
  const approvals = yield* Approvals
  const approvalRules = yield* ApprovalRules
  const agentTools = yield* AgentTools
  const hooks = yield* McpHooks

  const askApproval = (caller: LocalCaller, toolName: string, input: Readonly<Record<string, unknown>>) =>
    hooks.askRule(caller, `mcp__${SETTINGS_SERVER}__${toolName}`, input, null)

  /** Resolves a reachable profile on this host by id or name (own profile first, plus those granting `agent_access`). */
  const resolveProfile = Effect.fnUntraced(function* (caller: LocalCaller, ref: string | undefined) {
    const wanted = given(ref)
    if (wanted === null) {
      const own = (yield* reach.boards(caller)).find((p) => p.id === caller.task.profile_id)
      if (own === undefined) return yield* ToolError.notFound("profile")
      return own
    }
    if (wanted === "all") return yield* ToolError.notFound("profile all")
    const picked = yield* reach.pickBoards(caller, wanted)
    const found = picked[0]
    if (found === undefined) return yield* ToolError.notFound(`profile ${wanted}`)
    return found
  })

  /** Resolves an optional project ref (null when omitted for global tools). */
  const resolveOwner = Effect.fnUntraced(function* (caller: LocalCaller, projectRef: string | undefined, profile: string | undefined) {
    const ref = given(projectRef)
    if (ref === null) return null
    return (yield* reach.project(caller, ref, given(profile))).id
  })

  const getHost = settingsTool(GetHostSettings, () =>
    Effect.gen(function* () {
      const [current, allConfigs] = yield* Effect.all([hostSettings.get, configs.list], { concurrency: 1 })
      return {
        settings: current,
        available_experiments: EXPERIMENTS,
        default_prompts: { start_prompt: DEFAULT_START, review_prompt: DEFAULT_REVIEW, merge_prompt: DEFAULT_MERGE },
        agent_configs: allConfigs,
      }
    }),
  )

  const updateHost = settingsTool(UpdateHostSettings, (params, caller) =>
    Effect.gen(function* () {
      const current = yield* hostSettings.get
      const patch: { -readonly [K in keyof HostSettingsPatch]?: HostSettingsPatch[K] } = {}
      if (params.default_model !== undefined) patch.default_model = given(params.default_model)
      if (params.default_effort !== undefined) patch.default_effort = params.default_effort === "" ? null : params.default_effort
      if (params.default_permission_mode !== undefined) {
        patch.default_permission_mode = params.default_permission_mode === "" ? null : params.default_permission_mode
      }
      if (params.image_generator !== undefined) {
        patch.image_generator = params.image_generator === "" ? null : params.image_generator
      }
      if (params.scratch_host !== undefined) {
        const s = given(params.scratch_host)
        patch.scratch_host = s === null ? null : LinkId.make(s)
      }
      if (params.terminal_tools !== undefined) patch.terminal_tools = params.terminal_tools
      if (params.public_url !== undefined) patch.public_url = given(params.public_url)
      if (params.socks_proxy !== undefined) patch.socks_proxy = given(params.socks_proxy)
      if (params.release_prereleases !== undefined) patch.release_prereleases = params.release_prereleases
      if (params.settings_sync !== undefined) patch.settings_sync = params.settings_sync
      if (params.role !== undefined) patch.role = params.role
      if (params.experiments !== undefined) {
        patch.experiments = params.experiments
      } else if (params.enable_experiments !== undefined || params.disable_experiments !== undefined) {
        const known = new Set<string>(current.experiments ?? [])
        for (const e of params.enable_experiments ?? []) known.add(e)
        for (const e of params.disable_experiments ?? []) known.delete(e)
        patch.experiments = EXPERIMENTS.flatMap((e) => (known.has(e.id) ? [e.id] : []))
      }
      if (Object.keys(patch).length === 0) return yield* ToolError.other("nothing to change")
      const risky = Object.keys(patch).filter((k) => RISKY_HOST_FIELDS.has(k))
      if (risky.length > 0) {
        yield* askApproval(caller, UpdateHostSettings.name, {
          changes: patch,
          risky_fields: risky,
          ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
        })
      }
      return yield* hostSettings.update(patch).pipe(told)
    }),
  )

  const listProfiles = settingsTool(ListProfiles, (_params, caller) =>
    Effect.map(reach.boards(caller), (all) => all.map((p) => Object.assign({}, p, { is_own: p.id === caller.task.profile_id }))),
  )

  const updateProfile = settingsTool(
    UpdateProfile,
    (params, caller) =>
      Effect.gen(function* () {
        const target = yield* resolveProfile(caller, params.profile)
        const patch: { -readonly [K in keyof ProfilePatch]?: ProfilePatch[K] } = {}
        if (params.name !== undefined) {
          if (params.name.trim() === "") return yield* ToolError.other("name can't be blank")
          patch.name = params.name
        }
        if (params.default_model !== undefined) patch.default_model = given(params.default_model)
        if (params.default_output_style !== undefined) patch.default_output_style = given(params.default_output_style)
        if (params.agent_access !== undefined) patch.agent_access = params.agent_access
        if (params.github_account !== undefined) patch.github_account = given(params.github_account)
        if (params.clone_dir !== undefined) patch.clone_dir = given(params.clone_dir)
        if (params.asana_enabled !== undefined) patch.asana_enabled = params.asana_enabled
        if (params.limit_wait !== undefined) patch.limit_wait = params.limit_wait
        if (params.limit_switch !== undefined) patch.limit_switch = params.limit_switch
        if (params.reviewers !== undefined) patch.reviewers = params.reviewers === null ? [] : params.reviewers.map(toReviewer)
        if (params.summarizers !== undefined) patch.summarizers = params.summarizers === null ? [] : params.summarizers.map(toReviewer)
        if (params.merge_approval !== undefined) patch.merge_approval = params.merge_approval
        if (params.require_pr_approval !== undefined) patch.require_pr_approval = params.require_pr_approval
        if (params.claude_config_ids !== undefined) patch.claude_config_ids = params.claude_config_ids.map((id) => AgentConfigId.make(id))
        if (params.assistant_host !== undefined) {
          const h = given(params.assistant_host)
          patch.assistant_host = h === null ? null : LinkId.make(h)
        }
        if (params.assistant_config_id !== undefined) {
          const id = given(params.assistant_config_id)
          patch.assistant_config_id = id === null ? null : AgentConfigId.make(id)
        }
        if (params.threads_config_id !== undefined) {
          const id = given(params.threads_config_id)
          patch.threads_config_id = id === null ? null : AgentConfigId.make(id)
        }
        if (params.telemetry !== undefined) patch.telemetry = params.telemetry
        if (params.telemetry_titles !== undefined) patch.telemetry_titles = params.telemetry_titles
        if (params.tint !== undefined) patch.tint = given(params.tint)
        if (Object.keys(patch).length === 0) return yield* ToolError.other("nothing to change")
        const risky = Object.keys(patch).filter((k) => RISKY_PROFILE_FIELDS.has(k))
        if (risky.length > 0) {
          yield* askApproval(caller, UpdateProfile.name, {
            profile: { id: target.id, name: target.name },
            changes: patch,
            risky_fields: risky,
            ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
          })
        }
        return yield* profiles.update(target.id, patch).pipe(told)
      }),
    { keepNulls: true, prepare: (args) => Object.fromEntries(Object.entries(args).filter(([k, v]) => v !== null || PROFILE_NULLABLE.has(k))) },
  )

  const getApprovalRules = settingsTool(GetApprovalRules, (params, caller) =>
    Effect.gen(function* () {
      const target = yield* resolveProfile(caller, params.profile)
      return yield* approvalRules.get(target.id).pipe(told)
    }),
  )

  const setApprovalRules = settingsTool(SetApprovalRules, (params, caller) =>
    Effect.gen(function* () {
      const target = yield* resolveProfile(caller, params.profile)
      const update: { -readonly [K in keyof ApprovalRulesUpdate]?: ApprovalRulesUpdate[K] } = {}
      if (params.rules !== undefined) update.rules = params.rules
      if (params.expiry_minutes !== undefined) update.expiry_minutes = params.expiry_minutes
      if (params.reset !== undefined) update.reset = params.reset
      if (Object.keys(update).length === 0) return yield* ToolError.other("nothing to change")
      yield* askApproval(caller, SetApprovalRules.name, {
        profile: { id: target.id, name: target.name },
        update,
        ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
      })
      return yield* approvalRules.set(target.id, update).pipe(told)
    }),
  )

  const listProjects = settingsTool(SettingsListProjects, (params, caller) =>
    Effect.gen(function* () {
      const out: Array<JsonObject> = []
      const includeArchived = params.include_archived === true
      for (const b of yield* reach.pickBoards(caller, given(params.profile))) {
        for (const p of yield* projects.list(b.id)) {
          if (!includeArchived && p.archived_at !== null) continue
          out.push({
            ...projectJson(reach, p, b),
            archived: p.archived_at !== null,
            group_name: p.group_name,
            model: p.model,
            permission_mode: p.permission_mode,
          })
        }
      }
      return out
    }),
  )

  const getProject = settingsTool(SettingsGetProject, (params, caller) =>
    Effect.gen(function* () {
      const p = yield* reach.project(caller, params.project_id, given(params.profile))
      const board = yield* reach.profile(p.profile_id)
      if (board === null) return yield* ToolError.notFound("profile")
      return projectSettingsJson(reach, p, board)
    }),
  )

  const updateProject = settingsTool(
    UpdateProject,
    (params, caller) =>
      Effect.gen(function* () {
        const profile = given(params.profile)
        const request = Effect.gen(function* () {
          const patch = yield* projectPatch(params)
          return { project: yield* reach.projectOrOwn(caller, given(params.project_id), profile), patch, reason: given(params.reason) }
        })
        const p = yield* approvals.updateProject(asker(caller), request)
        const board = yield* reach.profile(p.profile_id)
        if (board === null) return yield* ToolError.notFound("profile")
        return projectSettingsJson(reach, p, board)
      }).pipe(told),
    { keepNulls: true, prepare: (args) => Object.fromEntries(Object.entries(args).filter(([k, v]) => v !== null || PROJECT_NULLABLE.has(k))) },
  )

  const createProject = settingsTool(CreateProject, (params, caller) =>
    Effect.gen(function* () {
      const profile = given(params.profile)
      const request = Effect.gen(function* () {
        const boards = yield* reach.pickBoards(caller, profile)
        const board = profile !== null ? boards[0] : boards.find((b) => b.id === caller.profile.id)
        if (board === undefined) return yield* ToolError.notFound(`profile ${caller.profile.name} on host ${reach.hostName}`)
        return { board, name: given(params.name), repo_path: params.repo_path, reason: given(params.reason) }
      })
      const p = yield* approvals.createProject(asker(caller), request)
      const board = yield* reach.profile(p.profile_id)
      if (board === null) return yield* ToolError.notFound("profile")
      return projectJson(reach, p, board)
    }).pipe(told),
  )

  const getAgentTools = settingsTool(GetAgentTools, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      return owner === null ? yield* agentTools.global : yield* agentTools.project(owner).pipe(mapSettingsError)
    }),
  )

  const updateProjectAgentTools = settingsTool(UpdateProjectAgentTools, (params, caller) =>
    Effect.gen(function* () {
      const p = yield* reach.project(caller, params.project_id, given(params.profile))
      const patch = {
        ...(params.disabled_skills === undefined ? {} : { disabled_skills: params.disabled_skills }),
        ...(params.disabled_mcp_servers === undefined ? {} : { disabled_mcp_servers: params.disabled_mcp_servers }),
      }
      if (Object.keys(patch).length === 0) return yield* ToolError.other("nothing to change")
      return yield* agentTools.updateProject(p.id, patch).pipe(mapSettingsError)
    }),
  )

  const setAgentToolSwitch = settingsTool(
    SetAgentToolSwitch,
    (params, caller) =>
      Effect.gen(function* () {
        const scopeId =
          params.scope === "profile"
            ? (yield* resolveProfile(caller, params.scope_id)).id
            : (yield* reach.project(caller, params.scope_id, given(params.profile))).id
        const itemId = given(params.item_id)
        const sourceId = given(params.source_id)
        // Enabling a global MCP server grants agents a new server: ask the user first.
        if (params.enabled === true && itemId !== null) {
          const globalTools = yield* agentTools.global
          const server = globalTools.mcp_servers.find((s) => s.id === itemId)
          if (server !== undefined) {
            yield* askApproval(caller, SetAgentToolSwitch.name, {
              scope: params.scope,
              scope_id: scopeId,
              mcp_server: { id: server.id, name: server.name },
              enabled: true,
              ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
            })
          }
        }
        const input: AgentToolSwitch = {
          scope: params.scope,
          scope_id: scopeId,
          ...(itemId === null ? {} : { item_id: itemId }),
          ...(sourceId === null ? {} : { source_id: sourceId }),
          enabled: params.enabled,
        }
        yield* agentTools.setSwitch(input).pipe(mapSettingsError)
        return { ok: true, scope: params.scope, scope_id: scopeId, item_id: itemId, source_id: sourceId, enabled: params.enabled }
      }),
    { keepNulls: true, prepare: (args) => Object.fromEntries(Object.entries(args).filter(([k, v]) => v !== null || k === "enabled")) },
  )

  const addSkill = settingsTool(AddSkill, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      const input: SkillInput = { content: params.content, ...(params.enabled === undefined ? {} : { enabled: params.enabled }) }
      return yield* agentTools.addSkill(owner, input).pipe(mapSettingsError)
    }),
  )

  const updateSkill = settingsTool(UpdateSkill, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      const input: SkillInput = {
        ...(params.content === undefined ? {} : { content: params.content }),
        ...(params.enabled === undefined ? {} : { enabled: params.enabled }),
      }
      if (Object.keys(input).length === 0) return yield* ToolError.other("nothing to change")
      return yield* agentTools.updateSkill(owner, params.id, input).pipe(mapSettingsError)
    }),
  )

  const removeSkill = settingsTool(RemoveSkill, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      yield* agentTools.removeSkill(owner, params.id).pipe(mapSettingsError)
      return { ok: true, removed: params.id }
    }),
  )

  const addMcpServer = settingsTool(AddMcpServer, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      const input: McpServerInput = {
        name: params.name,
        config: params.config,
        ...(params.enabled === undefined ? {} : { enabled: params.enabled }),
        ...(params.auto_allow === undefined ? {} : { auto_allow: params.auto_allow }),
      }
      yield* askApproval(caller, AddMcpServer.name, {
        scope: owner === null ? "global" : owner,
        server: input,
        ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
      })
      return yield* agentTools.addServer(owner, input).pipe(mapSettingsError)
    }),
  )

  const updateMcpServer = settingsTool(UpdateMcpServer, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      const input: McpServerInput = {
        ...(params.name === undefined ? {} : { name: params.name }),
        ...(params.config === undefined ? {} : { config: params.config }),
        ...(params.enabled === undefined ? {} : { enabled: params.enabled }),
        ...(params.auto_allow === undefined ? {} : { auto_allow: params.auto_allow }),
      }
      if (Object.keys(input).length === 0) return yield* ToolError.other("nothing to change")
      yield* askApproval(caller, UpdateMcpServer.name, {
        scope: owner === null ? "global" : owner,
        id: params.id,
        server: input,
        ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
      })
      return yield* agentTools.updateServer(owner, params.id, input).pipe(mapSettingsError)
    }),
  )

  const removeMcpServer = settingsTool(RemoveMcpServer, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* resolveOwner(caller, params.project_id, params.profile)
      yield* askApproval(caller, RemoveMcpServer.name, {
        scope: owner === null ? "global" : owner,
        id: params.id,
        ...(given(params.reason) === null ? {} : { reason: given(params.reason) }),
      })
      yield* agentTools.removeServer(owner, params.id).pipe(mapSettingsError)
      return { ok: true, removed: params.id }
    }),
  )

  const all: ReadonlyArray<RegisteredTool> = [
    getHost,
    updateHost,
    listProfiles,
    updateProfile,
    getApprovalRules,
    setApprovalRules,
    listProjects,
    getProject,
    updateProject,
    createProject,
    getAgentTools,
    updateProjectAgentTools,
    setAgentToolSwitch,
    addSkill,
    updateSkill,
    removeSkill,
    addMcpServer,
    updateMcpServer,
    removeMcpServer,
  ]
  return all.toSorted((a, b) => rank(a) - rank(b))
})

/** The dedicated `settings` MCP server's tools, registered in `Main.ts`. */
export const SettingsTools = McpServers.register(SETTINGS_SERVER, settingsTools)
