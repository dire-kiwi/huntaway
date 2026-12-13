import { Effect } from "effect"
import type { PermissionMode, Task } from "@huntaway/contracts"
import { forMode } from "@huntaway/shared"
import type { Rules } from "@huntaway/shared"
import { toJson } from "../../platform/columns.ts"
import { BUILDER_KEPT_FROM, LEARNING_BUILDER, learningBuilder } from "../../prompts/learning.ts"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM, settingsAgentDef } from "../../prompts/settingsAgent.ts"
import { expandHome } from "../adapterSupport.ts"
import type { LaunchSpec, McpRunSettings } from "../AgentDriver.ts"
import { LEARNING_SKILLS } from "../BuiltinSkills.ts"
import { claudeDisallowed, claudeHook, ghHook, hookSettings, needsPromptTool } from "../rules.ts"
import type { ClaudeHook } from "../rules.ts"
import {
  BOARD_SERVER,
  boardToolsAllowed,
  BROWSER_SERVER,
  CHROME_SERVER,
  claudeEffort,
  DESKTOP_SERVER,
  desktopAllowed,
  desktopDisallowed,
  GH_SERVER,
  GH_WRITES,
  ghAllowed,
  REVIEW_ALLOWED,
  REVIEW_DISALLOWED,
  SETTINGS_SERVER,
  SPACES_SERVER,
  spacesAllowed,
  spacesDisallowed,
  usesServer,
} from "./access.ts"
import type { RunTools } from "./access.ts"

export const PROMPT_TOOL = "stdio"
export const MCP_PROTOCOL = "2025-11-25"
export const INIT_PREFIX = "huntaway-init-"

export const BOARD_TIMEOUT_MS = 86_400_000
export const GH_TIMEOUT_MS = 900_000
export const DESKTOP_TIMEOUT_MS = 300_000
export const BROWSER_TIMEOUT_MS = 900_000
export const SPACES_TIMEOUT_MS = 3_600_000

// Enable TodoWrite (single-call list) rather than file-backed TaskCreate tools.
export const TODO_ENV: ReadonlyArray<readonly [string, string]> = [
  ["CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"],
  ["CLAUDE_CODE_ENABLE_TASKS", "0"],
]

export const TASK_ENV = "HUNTAWAY_TASK_ID"

export interface BoardManifest {
  readonly initializeResult: unknown
  readonly toolsListResult: { readonly tools: ReadonlyArray<unknown> }
}

export interface ServedServers {
  readonly gh: boolean
  readonly desktop: boolean
  readonly spaces?: boolean | undefined
  readonly browser?: boolean | undefined
  readonly settings?: boolean | undefined
  readonly plugins?: ReadonlyArray<PluginServer> | undefined
}

export interface PluginServer {
  readonly name: string
  readonly preApproved: boolean
  readonly tools?: ReadonlyArray<string> | undefined
}

export const pluginServers = (tools: RunTools, served: ServedServers): ReadonlyArray<PluginServer> =>
  (served.plugins ?? []).filter((p) => usesServer(tools, p.name, true))

export const activeServed = (tools: RunTools, served: ServedServers, settings = false): ServedServers => ({
  gh: usesServer(tools, GH_SERVER, served.gh),
  desktop: usesServer(tools, DESKTOP_SERVER, served.desktop),
  spaces: usesServer(tools, SPACES_SERVER, served.spaces === true),
  browser: usesServer(tools, BROWSER_SERVER, served.browser === true),
  settings: settings && served.settings === true,
  plugins: pluginServers(tools, served),
})

export const baseLaunchEnv = (
  tmp: string | null,
  taskId: string,
  configDir: string | null,
  home: string,
  configEnvKey: string,
  extra: ReadonlyArray<readonly [string, string]> = [],
): Array<readonly [string, string]> => {
  const dir = configDir !== null && configDir.trim() !== "" ? configDir : null
  return [
    ...(tmp === null ? [] : [["TMPDIR", tmp] as const]),
    [TASK_ENV, taskId],
    ...extra,
    ...(dir === null ? [] : [[configEnvKey, expandHome(dir, home)] as const]),
  ]
}

export interface CommonLaunchInput {
  readonly run: string
  readonly runDir: string
  readonly kind: "prompt" | "compact" | "review"
  readonly cwd: string
  readonly exe: string | null
  readonly home: string
  readonly configDir: string | null
  readonly tmp: string | null
  readonly model: string | null
  readonly effort: string | null
  readonly permissionMode: PermissionMode
  readonly tools: RunTools
  readonly served: ServedServers
  readonly githubAccount: string | null
  readonly prompt: string
  readonly promptId: string
  readonly systemPrompt: string
  readonly mcp: { readonly url: string; readonly secret: string; readonly manifest: BoardManifest }
}

export interface ClaudeLaunchInput extends CommonLaunchInput {
  readonly task: Pick<Task, "id" | "kind" | "merging" | "session_id"> & { readonly task_type?: Task["task_type"] }
  readonly program: string
  readonly apiEnv: ReadonlyArray<readonly [string, string]>
  readonly telemetryEnv: ReadonlyArray<readonly [string, string]>
  readonly resumeAt: string | null
  readonly outputStyle?: string | null | undefined
  readonly codeMode?: boolean | undefined
  readonly sessionCodeMode?: boolean | undefined
  readonly chrome?: boolean | undefined
  readonly builder?: { readonly model: string; readonly inProject: boolean } | null | undefined
  readonly rules: Rules | null
  readonly addDirs: ReadonlyArray<string>
  readonly attachmentDirs: ReadonlyArray<string>
}

export const userInput = (id: string, text: string): Effect.Effect<string> => toJson({ type: "user", uuid: id, message: { role: "user", content: text } })
export const interruptLine = (stopId: string): Effect.Effect<string> =>
  toJson({ type: "control_request", request_id: stopId, request: { subtype: "interrupt" } })
export const controlResponse = (response: unknown): Effect.Effect<string> => toJson({ type: "control_response", response })

export const initializeLine = (run: string, manifest: BoardManifest): Effect.Effect<string> =>
  toJson({
    type: "control_request",
    request_id: `${INIT_PREFIX}${run}`,
    request: {
      subtype: "initialize",
      sdkMcpServers: [BOARD_SERVER],
      sdkMcpServerConfigs: { [BOARD_SERVER]: { timeout: BOARD_TIMEOUT_MS, disableAutoBackground: true } },
      sdkMcpServerManifests: { [BOARD_SERVER]: manifest },
    },
  })

const toolNames = (manifest: BoardManifest): ReadonlyArray<string> =>
  manifest.toolsListResult.tools.flatMap((t) => (typeof t === "object" && t !== null && "name" in t && typeof t.name === "string" ? [t.name] : []))

const ghTool = (t: string) => `mcp__${GH_SERVER}__${t}`

export const boardServers = (
  input: Pick<ClaudeLaunchInput, "mcp" | "tools">,
  servers: ServedServers,
  inProcess: boolean,
  includeSettings = false,
): Record<string, unknown> => {
  const headers = { Authorization: `Bearer ${input.mcp.secret}` }
  const url = (name: string) => `${input.mcp.url}${name}`
  const out: Record<string, unknown> = {}
  if (!inProcess) out[BOARD_SERVER] = { type: "http", url: url(BOARD_SERVER), headers, timeout: BOARD_TIMEOUT_MS }
  if (servers.gh) out[GH_SERVER] = { type: "http", url: url(GH_SERVER), headers, timeout: GH_TIMEOUT_MS }
  if (servers.desktop) out[DESKTOP_SERVER] = { type: "http", url: url(DESKTOP_SERVER), headers, timeout: DESKTOP_TIMEOUT_MS }
  if (servers.spaces === true) out[SPACES_SERVER] = { type: "http", url: url(SPACES_SERVER), headers, timeout: SPACES_TIMEOUT_MS }
  if (servers.browser === true) out[BROWSER_SERVER] = { type: "http", url: url(BROWSER_SERVER), headers, timeout: BROWSER_TIMEOUT_MS }
  if (includeSettings && servers.settings === true) out[SETTINGS_SERVER] = { type: "http", url: url(SETTINGS_SERVER), headers, timeout: BOARD_TIMEOUT_MS }
  for (const p of servers.plugins ?? []) out[p.name] = { type: "http", url: url(p.name), headers }
  for (const [name, server] of Object.entries(input.tools.mcp_servers)) if (name !== BOARD_SERVER) out[name] = server
  return out
}

export const mcpRun = (settings: McpRunSettings, servers: ServedServers, task?: { readonly task_type?: string | null | undefined }): McpRunSettings => ({
  ...settings,
  ...(servers.spaces === true ? { spaces: true } : {}),
  ...(servers.browser === true ? { browser: true } : {}),
  ...(task?.task_type === "learning" && !settings.review ? { learning: true } : {}),
  ...((task?.task_type === "assistant" || task?.task_type === "routine") && !settings.review ? { assistant: true } : {}),
  ...(servers.settings === true ? { settings: true } : {}),
})

export const settingsAgents = (mcp: { readonly url: string; readonly secret: string }): Effect.Effect<string> =>
  toJson({
    [SETTINGS_AGENT]: {
      ...settingsAgentDef(),
      disallowedTools: SETTINGS_AGENT_KEPT_FROM.map((tool) => `mcp__${BOARD_SERVER}__${tool}`),
      mcpServers: [
        {
          [SETTINGS_SERVER]: {
            type: "http",
            url: `${mcp.url}${SETTINGS_SERVER}`,
            headers: { Authorization: `Bearer ${mcp.secret}` },
            timeout: BOARD_TIMEOUT_MS,
          },
        },
      ],
    },
  })

export const builderAgents = (model: string, inProject = true): Effect.Effect<string> =>
  toJson({
    [LEARNING_BUILDER]: {
      ...learningBuilder(model, inProject),
      skills: LEARNING_SKILLS,
      disallowedTools: BUILDER_KEPT_FROM.map((tool) => `mcp__${BOARD_SERVER}__${tool}`),
    },
  })

export const claudeLaunch = (input: ClaudeLaunchInput): Effect.Effect<LaunchSpec> =>
  Effect.gen(function* () {
    const { task, tools } = input
    const review = task.kind === "review"
    const takesInput = input.kind !== "compact"
    const inProcess = takesInput
    let prompt = takesInput ? `${yield* userInput(input.promptId, input.prompt)}\n` : input.prompt
    if (inProcess) prompt = `${yield* initializeLine(input.run, input.mcp.manifest)}\n${prompt}`

    const servers = activeServed(tools, input.served, takesInput && !review && task.task_type === "assistant")
    const args = ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
    if (takesInput) args.push("--input-format", "stream-json", "--replay-user-messages")
    args.push("--append-system-prompt-file", `${input.runDir}/system-prompt.md`, "--permission-mode", input.permissionMode)

    const rules = input.rules === null ? null : forMode(input.rules, input.permissionMode)
    const asks = takesInput && (input.permissionMode !== "bypassPermissions" || (rules !== null && needsPromptTool(rules)))
    if (asks) args.push("--permission-prompt-tool", PROMPT_TOOL)

    const hooks: Array<ClaudeHook> = []
    if (input.exe !== null) {
      if (servers.gh) hooks.push(ghHook(input.exe))
      const rulesHook = rules === null ? null : yield* claudeHook(input.exe, rules)
      if (rulesHook !== null) hooks.push(rulesHook)
    }
    const outputStyle = input.outputStyle ?? null
    const codeMode = task.session_id === null ? input.codeMode === true : input.sessionCodeMode === true
    if (hooks.length > 0 || outputStyle !== null || codeMode) args.push("--settings", yield* hookSettings(hooks, outputStyle, codeMode))

    args.push("--allowedTools", ...boardToolsAllowed(input.permissionMode, toolNames(input.mcp.manifest)))
    if (servers.desktop) args.push(...desktopAllowed())
    if (servers.spaces === true) args.push(...spacesAllowed())
    if (servers.browser === true) args.push(`mcp__${BROWSER_SERVER}`)
    // HE-164: the assistant's dedicated settings server (risky writes ask via Huntaway's own approval cards).
    if (servers.settings === true) args.push(`mcp__${SETTINGS_SERVER}`)
    for (const p of servers.plugins ?? []) if (p.preApproved) args.push(`mcp__${p.name}`)
    const ownGh = Object.hasOwn(tools.mcp_servers, GH_SERVER)
    if (!ownGh) args.push(...ghAllowed(task).map(ghTool))
    args.push(...tools.allowed)

    const disallowed = [...tools.disallowed, ...(rules === null ? [] : claudeDisallowed(rules))]
    if (servers.desktop) disallowed.push(...desktopDisallowed(review).map((t) => `mcp__${DESKTOP_SERVER}__${t}`))
    if (servers.spaces === true) disallowed.push(...spacesDisallowed(review).map((t) => `mcp__${SPACES_SERVER}__${t}`))
    if (review) {
      args.push(...REVIEW_ALLOWED)
      disallowed.push(...REVIEW_DISALLOWED)
      if (!ownGh) disallowed.push(...GH_WRITES.map(ghTool))
    }
    if (disallowed.length > 0) args.push("--disallowedTools", disallowed.join(" "))
    if (task.session_id !== null) {
      args.push("--resume", task.session_id)
      if (input.resumeAt !== null) args.push("--resume-session-at", input.resumeAt)
    }
    if (input.model !== null) args.push("--model", input.model)
    if (input.effort !== null) args.push("--effort", claudeEffort(input.effort))
    if (takesInput && !review && usesServer(tools, CHROME_SERVER, input.chrome === true)) args.push("--chrome")
    if (input.builder != null) args.push("--agents", yield* builderAgents(input.builder.model, input.builder.inProject))
    else if (servers.settings === true) args.push("--agents", yield* settingsAgents(input.mcp))
    const addDirs = [
      ...input.addDirs,
      ...(tools.skills_dir === null ? [] : [tools.skills_dir]),
      ...input.attachmentDirs,
      ...(input.tmp === null ? [] : [input.tmp]),
    ]
    for (const d of addDirs) args.push("--add-dir", d)
    args.push("--mcp-config", `${input.runDir}/mcp.json`)

    const env: Array<readonly [string, string]> = [
      ["MCP_TOOL_TIMEOUT", "86400000"],
      ...TODO_ENV,
      ...baseLaunchEnv(input.tmp, task.id, input.configDir, input.home, "CLAUDE_CONFIG_DIR", [...input.apiEnv, ...input.telemetryEnv]),
    ]
    return {
      program: input.program,
      args,
      env,
      cwd: input.cwd,
      configDir: input.configDir,
      prompt,
      input: takesInput,
      promptId: takesInput ? input.promptId : null,
      systemPrompt: input.systemPrompt,
      mcpServers: boardServers(input, servers, inProcess),
      mcpRun: mcpRun({ cwd: input.cwd, github_account: input.githubAccount, review, in_process: inProcess, desktop: servers.desktop }, servers, task),
    }
  })

export const recordedEffort = (effort: string | null): string => (effort === null ? "" : claudeEffort(effort).trim())
