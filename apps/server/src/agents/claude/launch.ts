import { Effect } from "effect"
import type { PermissionMode, Task } from "@huntaway/contracts"
import { forMode } from "@huntaway/shared"
import type { Rules } from "@huntaway/shared"
import { toJson } from "../../platform/columns.ts"
import { BUILDER_KEPT_FROM, LEARNING_BUILDER, learningBuilder } from "../../prompts/learning.ts"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM, settingsAgentDef } from "../../prompts/settingsAgent.ts"
import { LEARNING_SKILLS } from "../BuiltinSkills.ts"
import type { LaunchSpec, McpRunSettings } from "../AgentDriver.ts"
import { claudeDisallowed, claudeHook, ghHook, hookSettings, needsPromptTool } from "../rules.ts"
import type { ClaudeHook } from "../rules.ts"
import {
  BOARD_SERVER,
  boardToolsAllowed,
  claudeEffort,
  DESKTOP_SERVER,
  desktopAllowed,
  desktopDisallowed,
  GH_SERVER,
  GH_WRITES,
  ghAllowed,
  REVIEW_ALLOWED,
  REVIEW_DISALLOWED,
  CHROME_SERVER,
  SPACES_SERVER,
  spacesAllowed,
  spacesDisallowed,
  BROWSER_SERVER,
  SETTINGS_SERVER,
  usesServer,
} from "./access.ts"
import type { RunTools } from "./access.ts"

// How a Claude Code run is started (huntaway's agent/runner/launch.ts, its Claude half, and runs.ts `start`; inventory
// 01, section 5, "claude launch"): the argument list in order, the environment, `mcp.json`, the hooks and the two
// prompt lines. Pure given its input: what it needs of the board (the prompt, the system prompt, the rules, the
// project's tools, the board server's manifest and the run's MCP secret) is gathered by `Runs`, which writes the result
// to the run's folder (`RunDir.prepare`) and starts it (`Shim.spawn`).

/** What `--permission-prompt-tool` is for a run that is asked on its output (its `can_use_tool` control requests). */
export const PROMPT_TOOL = "stdio"
/** The MCP version whose handshake the `initialize` line gives Claude Code up front. */
export const MCP_PROTOCOL = "2025-11-25"
/** The request id of a run's `initialize` is this and the run's id; Claude Code's answer to it says whether it took the board's tools. */
export const INIT_PREFIX = "huntaway-init-"

/** Claude Code's per-server `timeout` (ms): without one, it gives up on an HTTP server's call after 5 minutes without news. */
export const BOARD_TIMEOUT_MS = 86_400_000
/** gh commands time out after 10 minutes. */
export const GH_TIMEOUT_MS = 900_000
/** A desktop call's own limit, but for its permission prompt, which Claude Code asks before it. */
export const DESKTOP_TIMEOUT_MS = 300_000
/** HE-62: a browser call: the first one on a host downloads Chrome (about 120 MB). */
export const BROWSER_TIMEOUT_MS = 900_000
/** A Spaces call: making the first Space on a host downloads and builds its image, which can take many minutes. */
export const SPACES_TIMEOUT_MS = 3_600_000

/**
 * Claude's task list tool (HA-316). Claude Code turns its todo tools off for models newer than Sonnet 4.6 and Haiku 4.5
 * unless `CLAUDE_CODE_ENABLE_TODO_TOOLS` is set, and then gives it TaskCreate and friends, which keep the list in files,
 * unless `CLAUDE_CODE_ENABLE_TASKS` is off: then it's TodoWrite, the list in one call, which the thread shows.
 */
export const TODO_ENV: ReadonlyArray<readonly [string, string]> = [
  ["CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"],
  ["CLAUDE_CODE_ENABLE_TASKS", "0"],
]

/** The environment variable a run's agent (and what it starts) carries its task in, so the board finds the servers it leaves listening. */
export const TASK_ENV = "HUNTAWAY_TASK_ID"

/** What the board's in-process server says of itself in the `initialize` line: its handshake's results (`sdkMcpServerManifests`). */
export interface BoardManifest {
  readonly initializeResult: unknown
  readonly toolsListResult: { readonly tools: ReadonlyArray<unknown> }
}

/** The board's HTTP MCP servers this server serves, besides the board's own (whose HTTP transport a compaction uses). */
export interface ServedServers {
  readonly gh: boolean
  /** Computer use is on for this host and it has a driver. */
  readonly desktop: boolean
  /** HE-37: Spaces are on for this host's agents and it has Docker. None when missing. */
  readonly spaces?: boolean | undefined
  /** HE-62: the task's own web browser (Chrome can run on this host). None when missing. */
  readonly browser?: boolean | undefined
  /** HE-164: the dedicated `settings` MCP server (served only to the profile's assistant). None when missing. */
  readonly settings?: boolean | undefined
  /** HE-34: the plugins' servers (docs/plan/15-plugins.md), by their plugins' ids. None when missing. */
  readonly plugins?: ReadonlyArray<PluginServer> | undefined
}

/** A plugin's MCP server, as a launch gives it to a run. */
export interface PluginServer {
  readonly name: string
  /** Its tools are called without asking (`--allowedTools mcp__<name>`, Codex's approved servers). */
  readonly preApproved: boolean
  /** Its registered tool names, for ACP's explicit `approved_mcp` allowlist. */
  readonly tools?: ReadonlyArray<string> | undefined
}

/** The plugins' servers a run gets: those its project neither turns off nor has a server of its own by the name of. */
export const pluginServers = (tools: RunTools, served: ServedServers): ReadonlyArray<PluginServer> =>
  (served.plugins ?? []).filter((p) => usesServer(tools, p.name, true))

export interface ClaudeLaunchInput {
  readonly run: string
  /** The run's folder (`RunDir.path`): `system-prompt.md` and `mcp.json` are named by their paths in it. */
  readonly runDir: string
  /** A `compact` run reads its prompt and nothing more; every other run takes input as it works. */
  readonly kind: "prompt" | "compact" | "review"
  readonly task: Pick<Task, "id" | "kind" | "merging" | "session_id"> & { readonly task_type?: Task["task_type"] }
  /** Where it works. */
  readonly cwd: string
  /** The `claude` to run (`ServerConfig.claudeBin`). */
  readonly program: string
  /** This server's launcher, which the gh and approval-rules hooks run; null for none (no hooks). */
  readonly exe: string | null
  /** The home folder, for a config folder given with `~`. */
  readonly home: string
  /** The config folder its conversation is kept in (`CLAUDE_CONFIG_DIR`), null for Claude Code's default. */
  readonly configDir: string | null
  /** The config's proxy (`ANTHROPIC_BASE_URL` and friends), if it has one. */
  readonly apiEnv: ReadonlyArray<readonly [string, string]>
  /** Telemetry's environment for the agent's own OpenTelemetry events, if any. */
  readonly telemetryEnv: ReadonlyArray<readonly [string, string]>
  /** The task's temp folder (its `TMPDIR`, and an `--add-dir`), if it has one. */
  readonly tmp: string | null
  /** A rewind's point in the session to resume at (`--resume-session-at`). */
  readonly resumeAt: string | null
  /** The first non-blank of the task's, project's, profile's and host's. */
  readonly model: string | null
  /** The task's or the host's, as given (`ultra` and `minimal` are mapped to Claude's). */
  readonly effort: string | null
  readonly permissionMode: PermissionMode
  /** HE-102: the task's output style (`/output-style`), given as a setting; null (or left out) for Claude Code's own settings'. */
  readonly outputStyle?: string | null | undefined
  /**
   * HE-107: the `code_mode` experiment is on, so a new conversation asks Claude Code for its Code Mode. Claude Code
   * decides whether the run gets it, and says so in a `system/notification` line when it doesn't. Left out: off.
   */
  readonly codeMode?: boolean | undefined
  /**
   * HE-107: the task's session works in Code Mode (`RunRepo.sessionCodeMode`). A resumed session keeps the mode it
   * started in, whatever the experiment says: Claude Code refuses to resume a Code Mode session in a run that isn't
   * asked for it, and tells a session that isn't, every run, that it goes on without. Left out: it doesn't.
   */
  readonly sessionCodeMode?: boolean | undefined
  /**
   * HE-145: the `claude_chrome` experiment is on, so the run starts with Claude in Chrome (`--chrome`): Claude Code's
   * own tools for the user's Chrome, through its extension. Not a review's or a compaction's, nor a run's whose project
   * turns the `claude-in-chrome` server off or has one of its own by that name. Left out: off.
   */
  readonly chrome?: boolean | undefined
  /**
   * HE-134: for a learning thread whose subject has a `build_model`, that model: the run is given the
   * `learning-builder` subagent on it (`--agents`), which builds the guide and prepares the questions. `inProject`: the
   * subject is a part of a project (HE-135: one of none has no repository, and its builder is told so). Left out: none.
   */
  readonly builder?: { readonly model: string; readonly inProject: boolean } | null | undefined
  /** The thread's approval rules (all modes'), if it has any. */
  readonly rules: Rules | null
  /** The project's own skills and MCP servers, and those it turns off. */
  readonly tools: RunTools
  readonly served: ServedServers
  /** The GitHub account its gh tools act as (`mcp-run.json`). */
  readonly githubAccount: string | null
  /** Folders it may read besides its own (its group's repositories, the task's documents folder…), in order. */
  readonly addDirs: ReadonlyArray<string>
  /** Folders of files attached to its prompt. */
  readonly attachmentDirs: ReadonlyArray<string>
  /** What it is sent first (for a compaction, `/compact …`). */
  readonly prompt: string
  /** The uuid of the prompt's stream-json message, whose echo its first turn waits for. */
  readonly promptId: string
  /** What it is told on top of Claude Code's own system prompt (`system-prompt.md`). */
  readonly systemPrompt: string
  /** The board's MCP servers: their URLs start with `url` (`<internal url>/api/mcp/<run id>/`), with the run's secret. */
  readonly mcp: { readonly url: string; readonly secret: string; readonly manifest: BoardManifest }
}

/** A stream-json user message, as the agent's input takes it. */
export const userInput = (id: string, text: string): Effect.Effect<string> => toJson({ type: "user", uuid: id, message: { role: "user", content: text } })

/** The `control_request` that asks the agent to end its turn now, for the stop `stopId` (`stop-<uuid>`). */
export const interruptLine = (stopId: string): Effect.Effect<string> =>
  toJson({ type: "control_request", request_id: stopId, request: { subtype: "interrupt" } })

/** A `control_response` line answering one of the agent's requests. */
export const controlResponse = (response: unknown): Effect.Effect<string> => toJson({ type: "control_response", response })

/**
 * The `initialize` control request that starts the input of a run that calls the board's tools on its output: it
 * registers the board's in-process server, with no time limit on its calls and none of them moved to the background
 * (they may wait on the user), and its handshake's results, so Claude Code needn't ask for them before the first turn.
 */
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

/** The names of the tools a manifest lists. */
const toolNames = (manifest: BoardManifest): ReadonlyArray<string> =>
  manifest.toolsListResult.tools.flatMap((t) => (typeof t === "object" && t !== null && "name" in t && typeof t.name === "string" ? [t.name] : []))

/** A gh server tool's name, as Claude Code calls it. */
const ghTool = (t: string) => `mcp__${GH_SERVER}__${t}`

/** `~` expanded against `home`. */
const expand = (path: string, home: string) => (path === "~" ? home : path.startsWith("~/") ? `${home}${path.slice(1)}` : path)

/** The run's `mcpServers` entries for the board's servers: HTTP, with the run's secret (a Codex run's too). */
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
  // HE-164: on Codex and ACP (which lack Claude Code's `--agents` per-subagent MCP servers), the assistant gets `settings` in `mcp.json`.
  if (includeSettings && servers.settings === true) {
    out[SETTINGS_SERVER] = { type: "http", url: url(SETTINGS_SERVER), headers, timeout: BOARD_TIMEOUT_MS }
  }
  // HE-34: the plugins' (already narrowed to the run's, `pluginServers`).
  for (const p of servers.plugins ?? []) out[p.name] = { type: "http", url: url(p.name), headers }
  // The project's own (which may replace any but the board's).
  for (const [name, server] of Object.entries(input.tools.mcp_servers)) if (name !== BOARD_SERVER) out[name] = server
  return out
}

/**
 * `mcp-run.json`, with `spaces`, `browser`, `learning`, `assistant`, and `settings` only for runs that have them (so
 * any other run is written as before).
 */
export const mcpRun = (settings: McpRunSettings, servers: ServedServers, task?: { readonly task_type?: string | null | undefined }): McpRunSettings => ({
  ...settings,
  ...(servers.spaces === true ? { spaces: true } : {}),
  ...(servers.browser === true ? { browser: true } : {}),
  ...(task?.task_type === "learning" && !settings.review ? { learning: true } : {}),
  ...((task?.task_type === "assistant" || task?.task_type === "routine") && !settings.review ? { assistant: true } : {}),
  ...(servers.settings === true ? { settings: true } : {}),
})

/**
 * HE-164: `--agents`' definition of the assistant's dedicated `settings` subagent, with its own `settings` MCP server
 * attached inline so only that subagent receives the settings tools.
 */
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

/**
 * HE-134: `--agents`' definition of a learning subject's builder (docs/plan/16-learning.md, "Two models"): on the model
 * the subject builds with (an alias or a model's id, as `--model` takes them), with both learning skills in its context
 * from the start (a subagent has none of its thread's), and without the board's tools that are the thread's own.
 */
export const builderAgents = (model: string, inProject = true): Effect.Effect<string> =>
  toJson({
    [LEARNING_BUILDER]: {
      ...learningBuilder(model, inProject),
      skills: LEARNING_SKILLS,
      disallowedTools: BUILDER_KEPT_FROM.map((tool) => `mcp__${BOARD_SERVER}__${tool}`),
    },
  })

/** What to run for a Claude Code run, and what goes in its folder. */
export const claudeLaunch = (input: ClaudeLaunchInput): Effect.Effect<LaunchSpec> =>
  Effect.gen(function* () {
    const { task, tools } = input
    const review = task.kind === "review"
    // Every run but a `/compact` takes messages while it works; the prompt is its first.
    const takesInput = input.kind !== "compact"
    // The board's tools are an in-process MCP server, called on the run's output and answered on its input, which the
    // `initialize` its input starts with registers. A compaction, which takes no input, would call them over HTTP.
    const inProcess = takesInput
    let prompt = takesInput ? `${yield* userInput(input.promptId, input.prompt)}\n` : input.prompt
    if (inProcess) prompt = `${yield* initializeLine(input.run, input.mcp.manifest)}\n${prompt}`

    const hasSettings = takesInput && !review && task.task_type === "assistant" && input.served.settings === true
    const servers: ServedServers = {
      gh: usesServer(tools, GH_SERVER, input.served.gh),
      desktop: usesServer(tools, DESKTOP_SERVER, input.served.desktop),
      spaces: usesServer(tools, SPACES_SERVER, input.served.spaces === true),
      browser: usesServer(tools, BROWSER_SERVER, input.served.browser === true),
      settings: hasSettings,
      plugins: pluginServers(tools, input.served),
    }
    const args = ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
    // Echoed back, the messages show where in the turn the agent took them in.
    if (takesInput) args.push("--input-format", "stream-json", "--replay-user-messages")
    // In a file rather than an argument: the assistant's memory and a project's documents can make it longer than the
    // most an argument may be (128 KiB on Linux).
    args.push("--append-system-prompt-file", `${input.runDir}/system-prompt.md`)
    args.push("--permission-mode", input.permissionMode)
    // The user's approval rules: a hook's ask goes to the permission prompt even in Bypass, which otherwise has none.
    const rules = input.rules === null ? null : forMode(input.rules, input.permissionMode)
    // Asked on the run's output and answered on its input. A compaction, which has no input, calls no tools, so it has
    // no prompt tool: Claude Code refuses what would need one.
    const asks = takesInput && (input.permissionMode !== "bypassPermissions" || (rules !== null && needsPromptTool(rules)))
    if (asks) args.push("--permission-prompt-tool", PROMPT_TOOL)
    const hooks: Array<ClaudeHook> = []
    if (input.exe !== null) {
      if (servers.gh) hooks.push(ghHook(input.exe))
      const rulesHook = rules === null ? null : yield* claudeHook(input.exe, rules)
      if (rulesHook !== null) hooks.push(rulesHook)
    }
    // The hooks, the task's output style, which outranks the user's and the project's settings files, and Code Mode,
    // which a `-p` run takes only from here (not from the environment or the settings files): for a new conversation
    // as the experiment says, for one it resumes as that session started.
    const outputStyle = input.outputStyle ?? null
    const codeMode = task.session_id === null ? input.codeMode === true : input.sessionCodeMode === true
    if (hooks.length > 0 || outputStyle !== null || codeMode) args.push("--settings", yield* hookSettings(hooks, outputStyle, codeMode))
    // The board's tools never need approval, nor do some of the gh server's, nor the desktop's that only look, nor a
    // plugin's whose tools only touch its own data (the docs plugin's).
    args.push("--allowedTools", ...boardToolsAllowed(input.permissionMode, toolNames(input.mcp.manifest)))
    if (servers.desktop) args.push(...desktopAllowed())
    if (servers.spaces === true) args.push(...spacesAllowed())
    // HE-62: the task's own browser, a sandboxed web page, asks nothing.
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
      // Reviewers read and report; they don't change the work.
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
    // HE-145: Claude in Chrome, whose tools act in the user's own browser: not a reviewer's, and a compaction calls none.
    // Off, nothing is said, so Claude Code's own setting for it stands.
    if (takesInput && !review && usesServer(tools, CHROME_SERVER, input.chrome === true)) args.push("--chrome")
    // HE-134: a learning subject's builder, on the model its guide and questions are built on.
    const builder = input.builder ?? null
    if (builder !== null) args.push("--agents", yield* builderAgents(builder.model, builder.inProject))
    // HE-164: the assistant's dedicated settings subagent, with its own `settings` MCP server.
    else if (hasSettings) args.push("--agents", yield* settingsAgents(input.mcp))
    const addDirs = [
      ...input.addDirs,
      ...(tools.skills_dir === null ? [] : [tools.skills_dir]),
      ...input.attachmentDirs,
      ...(input.tmp === null ? [] : [input.tmp]),
    ]
    for (const d of addDirs) args.push("--add-dir", d)
    args.push("--mcp-config", `${input.runDir}/mcp.json`)

    const configDir = input.configDir !== null && input.configDir.trim() !== "" ? input.configDir : null
    const env: Array<readonly [string, string]> = [
      // Permission prompts block until the user answers.
      ["MCP_TOOL_TIMEOUT", "86400000"],
      ...TODO_ENV,
      ...(input.tmp === null ? [] : [["TMPDIR", input.tmp] as const]),
      [TASK_ENV, task.id],
      ...input.apiEnv,
      ...input.telemetryEnv,
      ...(configDir === null ? [] : [["CLAUDE_CONFIG_DIR", expand(configDir, input.home)] as const]),
    ]
    const spec: LaunchSpec = {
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
    return spec
  })

/** The effort a run records (`runs.effort`): as the agent is given it, and "" for the agent's own default. */
export const recordedEffort = (effort: string | null): string => (effort === null ? "" : claudeEffort(effort).trim())
