import { Context, Effect, Layer, Ref, Schema } from "effect"
import { Tool } from "effect/ai"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { askedProtocol, METHOD_NOT_FOUND, rpcError, rpcResult } from "./jsonrpc.ts"
import type { RpcResponse } from "./jsonrpc.ts"
import {
  annotation,
  AssistantOnly,
  BOARD_SERVER,
  ForReviewers,
  isBuiltInServer,
  LearningOnly,
  listed,
  ownThread,
  ReviewersOnly,
  ToolError,
  toolArguments,
} from "./tool.ts"
import type { BuiltInServer, ListedTool, LocalCaller, McpCaller, ServerName, ToolArguments, ToolHandler } from "./tool.ts"

export const INSTRUCTIONS =
  "Tools for the Huntaway board, a kanban board where each task is worked by its own Claude agent. " +
  "The board has a profile for each Claude login (e.g. work, personal), each with its own projects and tasks. Besides your own " +
  "profile's, you can use the boards of the profiles that let your agents in (each profile chooses which, in Settings → Profiles). " +
  "list_projects shows every project you can use, labelled with its profile and host. The other tools take a project or task " +
  "from any of them by id or key; an unqualified key means your own profile's board first, and one used on several other boards " +
  "must be qualified as <profile>:<key> (e.g. work:SD-3) or with the profile argument. A task created in another profile's " +
  "project runs under that profile's Claude login. Don't create a project the user refers to as if it existed: if " +
  "list_projects doesn't show it, it may be on a profile's board you can't use, so ask the user. To split a piece of work into " +
  "smaller tasks that are each reviewed and merged on their own and then land together, create them with merges_into that " +
  "task (new subprojects can't be made any more); group related tasks, across projects too, in a pen."

export const GH_INSTRUCTIONS =
  "GitHub through the gh CLI, run outside any sandbox with the user's GitHub login. Use these tools instead of running gh in Bash (where it may not reach GitHub or its login, or act as the wrong account), and git_push instead of `git push` if that fails. They work in your working directory's repository by default; pass repo (OWNER/REPO) for another one, or dir to run in another checkout. pr_* tools take a pull request number, URL or branch, defaulting to the current branch's PR. For anything else, call the gh tool with gh's arguments."

export const ghInstructions = (account: string | null): string =>
  account === null ? GH_INSTRUCTIONS : `${GH_INSTRUCTIONS} They act as the GitHub account ${account}.`

export const DESKTOP_INSTRUCTIONS =
  "`desktop` drives native apps on the desktop of the computer you run on, through Cua Driver. Use it only when the " +
  "shell, files or other tools can't do the job. Find the app with `windows` (or `apps`, then `launch`), `read` its " +
  'window\'s accessibility tree (start with `query` to keep it small; `since: "latest"` gets only what changed), then ' +
  "`act` with a batch of steps on `element_token`s from that read: it reports what changed, so you rarely need another " +
  "read. Use `screen` to look, and pixels only for what the tree can't reach. Keep delivery in the background (the " +
  'default): don\'t bring windows to the front just to look, and use `delivery_mode: "foreground"` only when the user ' +
  "allows it. Target windows by `pid` and `window_id`. Give each `act`, `launch` and `clipboard` an `op_id`; if an " +
  "answer is lost, call `op_status` with it instead of acting again. The person at this computer may be using it: " +
  "leave it as you found it (close the windows you opened, not theirs). If the screen is locked or another task is " +
  "using the desktop, stop and say so; don't try to unlock it."

export const SPACES_INSTRUCTIONS =
  "`spaces` gives you Spaces: Linux desktops (Ubuntu with XFCE, Firefox and Chromium) in Docker on the board's host, each " +
  "with its own Cua Driver. `create_space` makes one and waits for it (with `reuse`, the default, one of that name is used " +
  "if it's there); `space_bash` runs a command in it as its desktop user. To use its desktop, call `space_list_tools` for " +
  "the driver's tools and `space_call_tool` to call them: `get_desktop_state` for a screenshot and its windows, " +
  "`get_window_state` with `query` for a window's accessibility tree, then `run_steps` with a batch of clicks and typing on " +
  "`element_token`s or pixels. Name a Space by its id or name. `space_view` gives the user a link to watch it. Stop or " +
  "delete the Spaces you made once you're done, unless the user wants to keep them; `delete_space` asks the user first. " +
  "To sign in to a website in a Space, `space_sign_in` types a password the user saved on the board, once they approve; " +
  "never ask the user for a password."

export const BROWSER_INSTRUCTIONS =
  "`browser` is your task's own web browser, which the user sees beside your thread on the board (streamed, or as a pane " +
  "of their desktop app). It runs on the board's host, so `localhost` and its ports are the ones your shell's servers " +
  "listen on. `navigate` loads a page (a port like 5173 opens http://localhost:5173) and waits for it; `snapshot` reads " +
  "the page as an outline with refs (e12); `click`, `type`, `press`, `hover` and `scroll` act on refs; `evaluate` runs " +
  "JavaScript in the page; `screenshot` shows it. Take a new snapshot after the page changes. Use it to check web work " +
  "you make, or to read a page the user points you to."

export const SETTINGS_INSTRUCTIONS =
  "`settings` manages Huntaway's global and per-project configuration on this host: host defaults and experiments " +
  "(`get_host_settings`, `update_host_settings`), profiles (`list_profiles`, `update_profile`), profile approval rules " +
  "(`get_approval_rules`, `set_approval_rules`), projects (`list_projects`, `get_project`, `update_project`, `create_project`), " +
  "and global or per-project skills and MCP servers (`get_agent_tools`, `update_project_agent_tools`, `set_agent_tool_switch`, " +
  "`add_skill`, `update_skill`, `remove_skill`, `add_mcp_server`, `update_mcp_server`, `remove_mcp_server`). " +
  "Inspect the current settings before changing them, only change what was asked for, and note that security-sensitive " +
  "changes ask the user to approve them first (give a clear `reason`)."
export const SERVER_INFO: { readonly [S in BuiltInServer]: { readonly name: string; readonly instructions: string | null } } = {
  huntaway: { name: "huntaway", instructions: INSTRUCTIONS },
  gh: { name: "huntaway-gh", instructions: GH_INSTRUCTIONS },
  desktop: { name: "huntaway-desktop", instructions: DESKTOP_INSTRUCTIONS },
  spaces: { name: "huntaway-spaces", instructions: SPACES_INSTRUCTIONS },
  browser: { name: "huntaway-browser", instructions: BROWSER_INSTRUCTIONS },
  settings: { name: "huntaway-settings", instructions: SETTINGS_INSTRUCTIONS },
}

export interface RegisteredTool {
  readonly tool: Tool.Any
  readonly args: ToolArguments
  readonly run: (args: Readonly<Record<string, unknown>>, caller: McpCaller) => Effect.Effect<unknown, ToolError>
}

interface HandledConfig {
  readonly parameters: Schema.Top & { readonly DecodingServices: never }
  readonly success: Schema.Top & { readonly EncodingServices: never }
  readonly failure: Schema.Top
  readonly failureMode: Tool.FailureMode
}

export const toolHandler = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: ToolHandler<Tool.Tool<string, Config, unknown>>,
): RegisteredTool => {
  const decode = Schema.decodeUnknownEffect(Schema.toCodecJson(tool.parametersSchema))
  const encode = Schema.encodeEffect(Schema.toCodecJson(tool.successSchema))
  return {
    tool,
    args: toolArguments(tool),
    run: (args, caller) =>
      decode(args).pipe(
        Effect.mapError((e) => ToolError.other(`${tool.name}'s arguments don't fit its schema: ${e.message}`)),
        Effect.flatMap((params) => handle(params, caller)),
        Effect.flatMap((result) => Effect.orDie(encode(result))),
      ),
  }
}

export const localToolHandler = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (
    params: Tool.Parameters<Tool.Tool<string, Config, unknown>>,
    caller: LocalCaller,
  ) => Effect.Effect<Tool.Success<Tool.Tool<string, Config, unknown>>, ToolError>,
): RegisteredTool => toolHandler(tool, (params, caller) => Effect.flatMap(ownThread(caller, tool.name), (local) => handle(params, local)))

const listedOn = (server: ServerName, tool: Tool.Any): ListedTool =>
  server === BOARD_SERVER ? listed(tool) : { ...listed(tool), annotations: { readOnlyHint: Context.get(tool.annotations, Tool.Readonly) } }

const offered = (server: ServerName, { tool }: RegisteredTool, audience: ToolAudience) => {
  if (server !== BOARD_SERVER) return true
  if (audience === "review") return annotation(tool, ForReviewers)
  if (annotation(tool, ReviewersOnly)) return false
  if (annotation(tool, LearningOnly)) return audience === "learning"
  if (annotation(tool, AssistantOnly)) return audience === "assistant"
  return true
}

export interface DefinedServer {
  readonly title: string
  readonly instructions: (run: RunId) => Effect.Effect<string | null>
  readonly offers: (run: RunId, tool: string) => Effect.Effect<boolean>
  readonly preApproved: boolean
  readonly maxRequestBytes: number
}

export class McpServers extends Context.Service<McpServers>()("huntaway-server/mcp/McpServers", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const registry = yield* Ref.make<Readonly<Record<ServerName, ReadonlyArray<RegisteredTool>>>>({
      huntaway: [],
      gh: [],
      desktop: [],
      spaces: [],
      browser: [],
      settings: [],
    })
    const definitions = yield* Ref.make<ReadonlyMap<ServerName, DefinedServer>>(new Map())
    const gates = yield* Ref.make<Readonly<Record<ServerName, Effect.Effect<boolean>>>>({})

    const toolsOf = (server: ServerName) => Effect.map(Ref.get(registry), (all) => all[server] ?? [])
    const find = (server: ServerName, name: string) => Effect.map(toolsOf(server), (all) => all.find((r) => r.tool.name === name))
    const tools = Effect.fnUntraced(function* (server: ServerName, audience: ToolAudience, run?: RunId) {
      const all = (yield* toolsOf(server)).filter((r) => offered(server, r, audience))
      const def = (yield* Ref.get(definitions)).get(server)
      const mine = def === undefined || run === undefined ? all : yield* Effect.filter(all, (r) => def.offers(run, r.tool.name), { concurrency: 1 })
      return mine.map((r) => listedOn(server, r.tool))
    })

    const resultOf = (protocol: string, name: string, instructions: string | null): Readonly<Record<string, unknown>> => ({
      protocolVersion: protocol,
      capabilities: { tools: {} },
      serverInfo: { name, version: config.version },
      ...(instructions === null ? {} : { instructions }),
    })
    const initializeResult = (server: ServerName, protocol: string, account: string | null = null) =>
      !isBuiltInServer(server)
        ? resultOf(protocol, server, null)
        : resultOf(protocol, SERVER_INFO[server].name, server === "gh" ? ghInstructions(account) : SERVER_INFO[server].instructions)
    const initialize = Effect.fnUntraced(function* (server: ServerName, protocol: string, account: string | null, run: RunId | undefined) {
      const def = (yield* Ref.get(definitions)).get(server)
      return def === undefined
        ? initializeResult(server, protocol, account)
        : resultOf(protocol, def.title, run === undefined ? null : yield* def.instructions(run))
    })

    return {
      define: (server: ServerName, definition: DefinedServer) => Ref.update(definitions, (all) => new Map(all).set(server, definition)),
      defined: Effect.gen(function* () {
        const [all, defs, open] = [yield* Ref.get(registry), yield* Ref.get(definitions), yield* Ref.get(gates)]
        const served = yield* Effect.filter(
          [...defs].filter(([name]) => (all[name] ?? []).length > 0),
          ([name]) => open[name] ?? Effect.succeed(true),
          { concurrency: 1 },
        )
        return served.map(([name, d]) => ({ name, preApproved: d.preApproved, tools: (all[name] ?? []).map((r) => r.tool.name) }))
      }),
      known: (server: ServerName) => (isBuiltInServer(server) ? Effect.succeed(true) : Effect.map(Ref.get(definitions), (all) => all.has(server))),
      maxRequestBytes: (server: ServerName) => Effect.map(Ref.get(definitions), (all) => all.get(server)?.maxRequestBytes ?? null),
      add: (server: ServerName, added: ReadonlyArray<RegisteredTool>) =>
        Ref.update(registry, (all) => {
          const names = new Set(added.map((r) => r.tool.name))
          return { ...all, [server]: [...(all[server] ?? []).filter((r) => !names.has(r.tool.name)), ...added] }
        }),
      serveWhen: (server: ServerName, gate: Effect.Effect<boolean>) => Ref.update(gates, (all) => ({ ...all, [server]: gate })),
      serves: (server: ServerName) =>
        Effect.gen(function* () {
          if (((yield* Ref.get(registry))[server] ?? []).length === 0) return false
          const gate = (yield* Ref.get(gates))[server]
          return gate === undefined ? true : yield* gate
        }),
      find,
      tools,
      initializeResult,
      answer: Effect.fn("McpServers.answer")(function* (
        server: ServerName,
        audience: ToolAudience,
        request: { readonly id: string | number; readonly method: string; readonly params: unknown },
        account?: string | null,
        run?: RunId,
      ): Effect.fn.Return<RpcResponse> {
        if (request.method === "initialize") return rpcResult(request.id, yield* initialize(server, askedProtocol(request.params), account ?? null, run))
        if (request.method === "ping") return rpcResult(request.id, {})
        if (request.method === "tools/list") return rpcResult(request.id, { tools: yield* tools(server, audience, run) })
        if (!isBuiltInServer(server) && (request.method === "resources/list" || request.method === "prompts/list"))
          return rpcResult(request.id, request.method === "resources/list" ? { resources: [] } : { prompts: [] })
        return rpcError(request.id, METHOD_NOT_FOUND, `method not found: ${request.method}`)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(McpServers, McpServers.make)
  static readonly register = <E = never, R = never>(
    server: ServerName,
    tools: ReadonlyArray<RegisteredTool> | Effect.Effect<ReadonlyArray<RegisteredTool>, E, R>,
  ) =>
    Layer.fresh(
      Layer.effectDiscard(
        Effect.gen(function* () {
          yield* (yield* McpServers).add(server, Effect.isEffect(tools) ? yield* tools : tools)
        }),
      ),
    )
}
