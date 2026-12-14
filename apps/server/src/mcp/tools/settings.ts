import { Effect } from "effect"
import type { Tool } from "effect/ai"
import { AgentConfigId, EXPERIMENTS, LinkId } from "@huntaway/contracts"
import type {
  AgentToolSwitch,
  ApprovalRulesUpdate,
  HostSettingsPatch,
  McpServerInput,
  ProfileId,
  ProfilePatch,
  ProjectId,
  Reviewer,
  SkillInput,
} from "@huntaway/contracts"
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
import { asker, boardTool, given, told, toolErrorOf } from "./common.ts"
import type { BoardToolOptions, JsonObject, ServiceError } from "./common.ts"
import { CreateProject, PROJECT_NULLABLE, projectJson, projectPatch, projectSettingsJson, UpdateProject } from "./projects.ts"
import * as Defs from "./settingsDefs.ts"
import type { ReviewerInput } from "./settingsDefs.ts"

export const ASSISTANT_ONLY_SETTINGS =
  "The settings MCP server is only available to the profile's assistant. Ask the assistant for any Huntaway config changes."

const RISKY_HOST = new Set(["default_permission_mode", "terminal_tools", "public_url", "socks_proxy", "role"])
const RISKY_PROFILE = new Set([
  "agent_access",
  "github_account",
  "claude_config_ids",
  "assistant_host",
  "assistant_config_id",
  "threads_config_id",
  "clone_dir",
])

type SettingsServiceError = ServiceError | ToolNotFound | ToolInvalid | ToolConflict

const mapSettingsError = <A, R>(self: Effect.Effect<A, SettingsServiceError, R>): Effect.Effect<A, ToolError, R> =>
  Effect.mapError(self, (e) =>
    e._tag === "ToolNotFound"
      ? ToolError.notFound(`${e.what} ${e.id}`)
      : e._tag === "ToolInvalid"
        ? ToolError.other(e.reason)
        : e._tag === "ToolConflict"
          ? ToolError.other(e.detail)
          : toolErrorOf(e),
  )

type HandledConfig = Parameters<typeof boardTool>[0] extends Tool.Tool<string, infer C, unknown> ? C : never

const settingsTool = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (params: Tool.Parameters<Tool.Tool<string, Config, unknown>>, caller: LocalCaller) => Effect.Effect<unknown, ToolError>,
  options?: BoardToolOptions,
): RegisteredTool =>
  boardTool(
    tool,
    (params, caller) =>
      Effect.flatMap(ownThread(caller, tool.name), (local) =>
        local.task.kind !== "task" || local.task.task_type !== "assistant"
          ? Effect.fail(ToolError.other(ASSISTANT_ONLY_SETTINGS))
          : local.mode === "plan" && !annotation(tool, ForPlanning)
            ? Effect.fail(ToolError.other(`${tool.name} isn't available in plan mode: until the user approves your plan, you can only inspect settings.`))
            : handle(params, local),
      ),
    options,
  )

const blank = <T extends string>(v: T | ""): T | null => (v === "" ? null : v)
const givenId = <T>(v: string, make: (s: string) => T): T | null => {
  const s = given(v)
  return s === null ? null : make(s)
}
const givenLink = (v: string) => givenId(v, (s) => LinkId.make(s))
const givenConfig = (v: string) => givenId(v, (s) => AgentConfigId.make(s))
const nonEmpty = <T extends object>(patch: T) => (Object.keys(patch).length === 0 ? Effect.fail(ToolError.other("nothing to change")) : Effect.succeed(patch))
const copyDefined = <T extends object, K extends keyof T>(dst: T, src: { readonly [P in K]?: T[P] }, keys: ReadonlyArray<K>) => {
  for (const k of keys) if (src[k] !== undefined) dst[k] = src[k]
}
const copyGiven = <K extends string>(
  dst: { [P in K]?: string | null | undefined },
  src: { readonly [P in K]?: string | undefined },
  keys: ReadonlyArray<K>,
) => {
  for (const k of keys) if (src[k] !== undefined) dst[k] = given(src[k])
}
const pickDefined = <T extends object, K extends keyof T>(src: { readonly [P in K]?: T[P] }, keys: ReadonlyArray<K>): { -readonly [P in K]?: T[P] } => {
  const dst: { -readonly [P in K]?: T[P] } = {}
  copyDefined(dst, src, keys)
  return dst
}

const toReviewer = (r: ReviewerInput): Reviewer => ({
  claude_config_id: r.claude_config_id === undefined ? null : AgentConfigId.make(r.claude_config_id),
  model: r.model ?? null,
  effort: r.effort ?? null,
  ...pickDefined(r, ["name", "skills", "prompt"]),
})

const rank = (r: RegisteredTool) => {
  const i = SETTINGS_TOOLS.indexOf(r.tool.name)
  return i === -1 ? SETTINGS_TOOLS.length : i
}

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

  const askApproval = (caller: LocalCaller, toolName: string, input: Readonly<Record<string, unknown>>, reason?: string) =>
    hooks.askRule(caller, `mcp__${SETTINGS_SERVER}__${toolName}`, given(reason) === null ? input : { ...input, reason: given(reason) }, null)

  const approveRisky = (
    caller: LocalCaller,
    toolName: string,
    patch: Readonly<Record<string, unknown>>,
    riskyFields: ReadonlySet<string>,
    reason: string | undefined,
    extra: Readonly<Record<string, unknown>> = {},
  ) => {
    const risky = Object.keys(patch).filter((k) => riskyFields.has(k))
    return risky.length === 0 ? Effect.void : askApproval(caller, toolName, { ...extra, changes: patch, risky_fields: risky }, reason)
  }

  const resolveProfile = Effect.fnUntraced(function* (caller: LocalCaller, ref: string | undefined) {
    const wanted = given(ref)
    if (wanted === null) return (yield* reach.boards(caller)).find((p) => p.id === caller.task.profile_id) ?? (yield* ToolError.notFound("profile"))
    if (wanted === "all") return yield* ToolError.notFound("profile all")
    return (yield* reach.pickBoards(caller, wanted))[0] ?? (yield* ToolError.notFound(`profile ${wanted}`))
  })

  const withOwner = (
    caller: LocalCaller,
    p: { readonly project_id?: string; readonly profile?: string },
    run: (owner: ProjectId | null) => Effect.Effect<unknown, SettingsServiceError>,
  ) => {
    const ref = given(p.project_id)
    const owner = ref === null ? Effect.succeed(null) : Effect.map(reach.project(caller, ref, given(p.profile)), (proj) => proj.id)
    return Effect.flatMap(owner, run).pipe(mapSettingsError)
  }

  const projectBoard = (profileId: ProfileId) =>
    Effect.filterOrFail(
      reach.profile(profileId),
      (b) => b !== null,
      () => ToolError.notFound("profile"),
    )

  const all: ReadonlyArray<RegisteredTool> = [
    settingsTool(Defs.GetHostSettings, () =>
      Effect.map(Effect.all([hostSettings.get, configs.list], { concurrency: 1 }), ([settings, agent_configs]) => ({
        settings,
        available_experiments: EXPERIMENTS,
        default_prompts: { start_prompt: DEFAULT_START, review_prompt: DEFAULT_REVIEW, merge_prompt: DEFAULT_MERGE },
        agent_configs,
      })),
    ),

    settingsTool(Defs.UpdateHostSettings, (params, caller) =>
      Effect.gen(function* () {
        const current = yield* hostSettings.get
        const patch: { -readonly [K in keyof HostSettingsPatch]?: HostSettingsPatch[K] } = {}
        copyGiven(patch, params, ["default_model", "public_url", "socks_proxy"])
        copyDefined(patch, params, ["terminal_tools", "release_prereleases", "settings_sync", "role"])
        if (params.default_effort !== undefined) patch.default_effort = blank(params.default_effort)
        if (params.default_permission_mode !== undefined) patch.default_permission_mode = blank(params.default_permission_mode)
        if (params.image_generator !== undefined) patch.image_generator = blank(params.image_generator)
        if (params.scratch_host !== undefined) patch.scratch_host = givenLink(params.scratch_host)
        if (params.experiments !== undefined) {
          patch.experiments = params.experiments
        } else if (params.enable_experiments !== undefined || params.disable_experiments !== undefined) {
          const known = new Set<string>(current.experiments ?? [])
          for (const e of params.enable_experiments ?? []) known.add(e)
          for (const e of params.disable_experiments ?? []) known.delete(e)
          patch.experiments = EXPERIMENTS.flatMap((e) => (known.has(e.id) ? [e.id] : []))
        }
        yield* nonEmpty(patch)
        yield* approveRisky(caller, Defs.UpdateHostSettings.name, patch, RISKY_HOST, params.reason)
        return yield* hostSettings.update(patch).pipe(told)
      }),
    ),

    settingsTool(Defs.ListProfiles, (_params, caller) =>
      Effect.map(reach.boards(caller), (boards) => boards.map((p) => Object.assign({}, p, { is_own: p.id === caller.task.profile_id }))),
    ),

    settingsTool(
      Defs.UpdateProfile,
      (params, caller) =>
        Effect.gen(function* () {
          const target = yield* resolveProfile(caller, params.profile)
          const patch: { -readonly [K in keyof ProfilePatch]?: ProfilePatch[K] } = {}
          if (params.name !== undefined) {
            if (params.name.trim() === "") return yield* ToolError.other("name can't be blank")
            patch.name = params.name
          }
          copyGiven(patch, params, ["default_model", "default_output_style", "github_account", "clone_dir", "tint"])
          copyDefined(patch, params, [
            "agent_access",
            "asana_enabled",
            "limit_wait",
            "limit_switch",
            "merge_approval",
            "require_pr_approval",
            "telemetry",
            "telemetry_titles",
          ])
          if (params.reviewers !== undefined) patch.reviewers = params.reviewers === null ? [] : params.reviewers.map(toReviewer)
          if (params.summarizers !== undefined) patch.summarizers = params.summarizers === null ? [] : params.summarizers.map(toReviewer)
          if (params.claude_config_ids !== undefined) patch.claude_config_ids = params.claude_config_ids.map((id) => AgentConfigId.make(id))
          if (params.assistant_host !== undefined) patch.assistant_host = givenLink(params.assistant_host)
          if (params.assistant_config_id !== undefined) patch.assistant_config_id = givenConfig(params.assistant_config_id)
          if (params.threads_config_id !== undefined) patch.threads_config_id = givenConfig(params.threads_config_id)
          yield* nonEmpty(patch)
          yield* approveRisky(caller, Defs.UpdateProfile.name, patch, RISKY_PROFILE, params.reason, { profile: { id: target.id, name: target.name } })
          return yield* profiles.update(target.id, patch).pipe(told)
        }),
      { keepNulls: ["reviewers", "summarizers"] },
    ),

    settingsTool(Defs.GetApprovalRules, (params, caller) =>
      Effect.flatMap(resolveProfile(caller, params.profile), (target) => approvalRules.get(target.id).pipe(told)),
    ),

    settingsTool(Defs.SetApprovalRules, (params, caller) =>
      Effect.gen(function* () {
        const target = yield* resolveProfile(caller, params.profile)
        const update: ApprovalRulesUpdate = yield* nonEmpty(pickDefined(params, ["rules", "expiry_minutes", "reset"]))
        yield* askApproval(caller, Defs.SetApprovalRules.name, { profile: { id: target.id, name: target.name }, update }, params.reason)
        return yield* approvalRules.set(target.id, update).pipe(told)
      }),
    ),

    settingsTool(Defs.SettingsListProjects, (params, caller) =>
      Effect.gen(function* () {
        const out: Array<JsonObject> = []
        for (const b of yield* reach.pickBoards(caller, given(params.profile))) {
          for (const p of yield* projects.list(b.id)) {
            if (params.include_archived !== true && p.archived_at !== null) continue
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
    ),

    settingsTool(Defs.SettingsGetProject, (params, caller) =>
      Effect.gen(function* () {
        const p = yield* reach.project(caller, params.project_id, given(params.profile))
        return projectSettingsJson(reach, p, yield* projectBoard(p.profile_id))
      }),
    ),

    settingsTool(
      UpdateProject,
      (params, caller) =>
        Effect.gen(function* () {
          const request = Effect.gen(function* () {
            const patch = yield* projectPatch(params)
            return { project: yield* reach.projectOrOwn(caller, given(params.project_id), given(params.profile)), patch, reason: given(params.reason) }
          })
          const p = yield* approvals.updateProject(asker(caller), request)
          return projectSettingsJson(reach, p, yield* projectBoard(p.profile_id))
        }).pipe(told),
      { keepNulls: [...PROJECT_NULLABLE] },
    ),

    settingsTool(CreateProject, (params, caller) =>
      Effect.gen(function* () {
        const profile = given(params.profile)
        const request = Effect.gen(function* () {
          const boards = yield* reach.pickBoards(caller, profile)
          const board = profile !== null ? boards[0] : boards.find((b) => b.id === caller.profile.id)
          if (board === undefined) return yield* ToolError.notFound(`profile ${caller.profile.name} on host ${reach.hostName}`)
          return { board, name: given(params.name), repo_path: params.repo_path, reason: given(params.reason) }
        })
        const p = yield* approvals.createProject(asker(caller), request)
        return projectJson(reach, p, yield* projectBoard(p.profile_id))
      }).pipe(told),
    ),

    settingsTool(Defs.GetAgentTools, (params, caller) =>
      withOwner(caller, params, (owner) => (owner === null ? agentTools.global : agentTools.project(owner))),
    ),

    settingsTool(Defs.UpdateProjectAgentTools, (params, caller) =>
      Effect.gen(function* () {
        const p = yield* reach.project(caller, params.project_id, given(params.profile))
        const patch = yield* nonEmpty(pickDefined(params, ["disabled_skills", "disabled_mcp_servers"]))
        return yield* agentTools.updateProject(p.id, patch).pipe(mapSettingsError)
      }),
    ),

    settingsTool(
      Defs.SetAgentToolSwitch,
      (params, caller) =>
        Effect.gen(function* () {
          const scopeId =
            params.scope === "profile"
              ? (yield* resolveProfile(caller, params.scope_id)).id
              : (yield* reach.project(caller, params.scope_id, given(params.profile))).id
          const itemId = given(params.item_id)
          const sourceId = given(params.source_id)
          if (params.enabled === true && itemId !== null) {
            const server = (yield* agentTools.global).mcp_servers.find((s) => s.id === itemId)
            if (server !== undefined) {
              yield* askApproval(
                caller,
                Defs.SetAgentToolSwitch.name,
                { scope: params.scope, scope_id: scopeId, mcp_server: { id: server.id, name: server.name }, enabled: true },
                params.reason,
              )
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
      { keepNulls: ["enabled"] },
    ),

    settingsTool(Defs.AddSkill, (params, caller) =>
      withOwner(caller, params, (owner) => agentTools.addSkill(owner, { content: params.content, ...pickDefined(params, ["enabled"]) })),
    ),

    settingsTool(Defs.UpdateSkill, (params, caller) =>
      withOwner(caller, params, (owner) =>
        Effect.flatMap(nonEmpty(pickDefined(params, ["content", "enabled"])), (input: SkillInput) => agentTools.updateSkill(owner, params.id, input)),
      ),
    ),

    settingsTool(Defs.RemoveSkill, (params, caller) =>
      withOwner(caller, params, (owner) => Effect.as(agentTools.removeSkill(owner, params.id), { ok: true, removed: params.id })),
    ),

    settingsTool(Defs.AddMcpServer, (params, caller) =>
      withOwner(caller, params, (owner) => {
        const input: McpServerInput = { name: params.name, config: params.config, ...pickDefined(params, ["enabled", "auto_allow"]) }
        return Effect.andThen(
          askApproval(caller, Defs.AddMcpServer.name, { scope: owner ?? "global", server: input }, params.reason),
          agentTools.addServer(owner, input),
        )
      }),
    ),

    settingsTool(Defs.UpdateMcpServer, (params, caller) =>
      withOwner(caller, params, (owner) =>
        Effect.gen(function* () {
          const input: McpServerInput = yield* nonEmpty(pickDefined(params, ["name", "config", "enabled", "auto_allow"]))
          yield* askApproval(caller, Defs.UpdateMcpServer.name, { scope: owner ?? "global", id: params.id, server: input }, params.reason)
          return yield* agentTools.updateServer(owner, params.id, input)
        }),
      ),
    ),

    settingsTool(Defs.RemoveMcpServer, (params, caller) =>
      withOwner(caller, params, (owner) =>
        Effect.andThen(
          askApproval(caller, Defs.RemoveMcpServer.name, { scope: owner ?? "global", id: params.id }, params.reason),
          Effect.as(agentTools.removeServer(owner, params.id), { ok: true, removed: params.id }),
        ),
      ),
    ),
  ]

  return all.toSorted((a, b) => rank(a) - rank(b))
})

export const SettingsTools = McpServers.register(SETTINGS_SERVER, settingsTools)
