import { Context, Effect, Layer, Ref, Schema } from "effect"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import { Tool } from "effect/ai"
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

// The board's MCP servers (docs/plan/07-agents.md, Board tools): which tools each has, with their handlers, and the
// part of the protocol that calls nothing (`initialize`, `ping`, `tools/list`). Areas register their tools' handlers
// with `McpServers.register` (3.2 the board's, M4 gh's…); `ToolCalls` runs the calls.

/** Sent with `initialize`; Claude Code adds it to the agent's system prompt. Copied word for word. */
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

/** The gh server's (huntaway's mcp/gh_mcp.ts), copied word for word; a run with a GitHub account is told which (`ghInstructions`). */
export const GH_INSTRUCTIONS =
  "GitHub through the gh CLI, run outside any sandbox with the user's GitHub login. Use these tools instead of running gh in Bash (where it may not reach GitHub or its login, or act as the wrong account), and git_push instead of `git push` if that fails. They work in your working directory's repository by default; pass repo (OWNER/REPO) for another one, or dir to run in another checkout. pr_* tools take a pull request number, URL or branch, defaulting to the current branch's PR. For anything else, call the gh tool with gh's arguments."

/** What the gh server tells a run whose tools act as `account`. */
export const ghInstructions = (account: string | null): string =>
  account === null ? GH_INSTRUCTIONS : `${GH_INSTRUCTIONS} They act as the GitHub account ${account}.`

/** 6.10: the desktop server's (huntaway's mcp/desktop_mcp.ts), copied word for word. */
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

/** HE-37: the spaces server's. */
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

/** HE-62: the browser server's. */
export const BROWSER_INSTRUCTIONS =
  "`browser` is your task's own web browser, which the user sees beside your thread on the board (streamed, or as a pane " +
  "of their desktop app). It runs on the board's host, so `localhost` and its ports are the ones your shell's servers " +
  "listen on. `navigate` loads a page (a port like 5173 opens http://localhost:5173) and waits for it; `snapshot` reads " +
  "the page as an outline with refs (e12); `click`, `type`, `press`, `hover` and `scroll` act on refs; `evaluate` runs " +
  "JavaScript in the page; `screenshot` shows it. Take a new snapshot after the page changes. Use it to check web work " +
  "you make, or to read a page the user points you to."

/** HE-164: the dedicated settings server's instructions (for the assistant's settings agent). */
export const SETTINGS_INSTRUCTIONS =
  "`settings` manages Huntaway's global and per-project configuration on this host: host defaults and experiments " +
  "(`get_host_settings`, `update_host_settings`), profiles (`list_profiles`, `update_profile`), profile approval rules " +
  "(`get_approval_rules`, `set_approval_rules`), projects (`list_projects`, `get_project`, `update_project`, `create_project`), " +
  "and global or per-project skills and MCP servers (`get_agent_tools`, `update_project_agent_tools`, `set_agent_tool_switch`, " +
  "`add_skill`, `update_skill`, `remove_skill`, `add_mcp_server`, `update_mcp_server`, `remove_mcp_server`). " +
  "Inspect the current settings before changing them, only change what was asked for, and note that security-sensitive " +
  "changes ask the user to approve them first (give a clear `reason`)."

/** What each server says it is in `initialize` (`serverInfo.name`, `instructions`). gh's name the run's account (`ghInstructions`). */
export const SERVER_INFO: { readonly [S in BuiltInServer]: { readonly name: string; readonly instructions: string | null } } = {
  huntaway: { name: "huntaway", instructions: INSTRUCTIONS },
  gh: { name: "huntaway-gh", instructions: GH_INSTRUCTIONS },
  desktop: { name: "huntaway-desktop", instructions: DESKTOP_INSTRUCTIONS },
  spaces: { name: "huntaway-spaces", instructions: SPACES_INSTRUCTIONS },
  browser: { name: "huntaway-browser", instructions: BROWSER_INSTRUCTIONS },
  settings: { name: "huntaway-settings", instructions: SETTINGS_INSTRUCTIONS },
}

/** A tool with its handler, over JSON: what `ToolCalls` runs. */
export interface RegisteredTool {
  readonly tool: Tool.Any
  /** Its argument names and required ones, for the argument check. */
  readonly args: ToolArguments
  /** The handler, given the checked arguments: decodes them with the tool's schema and encodes its result as JSON. */
  readonly run: (args: Readonly<Record<string, unknown>>, caller: McpCaller) => Effect.Effect<unknown, ToolError>
}

/** The schemas of a tool a server can run: its parameters decode, and its result encodes, with no services. */
interface HandledConfig {
  readonly parameters: Schema.Top & { readonly DecodingServices: never }
  readonly success: Schema.Top & { readonly EncodingServices: never }
  readonly failure: Schema.Top
  readonly failureMode: Tool.FailureMode
}

/**
 * `tool`'s handler, `handle`, as a server runs it: the arguments decoded with the tool's parameters schema (an argument
 * of the wrong type is an error that says so), the result encoded with its success schema.
 */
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

/**
 * `toolHandler` for a tool of a server only this host's runs are given (the desktop's, 6.10): its caller is an agent on
 * this host, with its run and thread; any other is refused as a thread tool is (M7's callers from other hosts).
 */
export const localToolHandler = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (
    params: Tool.Parameters<Tool.Tool<string, Config, unknown>>,
    caller: LocalCaller,
  ) => Effect.Effect<Tool.Success<Tool.Tool<string, Config, unknown>>, ToolError>,
): RegisteredTool => toolHandler(tool, (params, caller) => Effect.flatMap(ownThread(caller, tool.name), (local) => handle(params, local)))

/**
 * A tool as a server lists it. The board's servers but its own say whether each only reads (`readOnlyHint`): Codex
 * runs those without asking.
 */
const listedOn = (server: ServerName, tool: Tool.Any): ListedTool =>
  server === BOARD_SERVER ? listed(tool) : { ...listed(tool), annotations: { readOnlyHint: Context.get(tool.annotations, Tool.Readonly) } }

/**
 * The tools a server offers a run: on the board's own, a review thread's run gets the reviewers' tools, a learning
 * thread's gets the learning ones besides regular thread tools, an assistant/routine thread's gets the assistant-only
 * tools besides regular thread tools, and any other run gets only the regular thread tools (`ToolAudience`). The other
 * servers offer every run all of theirs (a reviewer's gh writes are the CLI's to refuse, and `settings` is only served
 * to assistant runs).
 */
const offered = (server: ServerName, registered: RegisteredTool, audience: ToolAudience) => {
  if (server !== BOARD_SERVER) return true
  if (audience === "review") return annotation(registered.tool, ForReviewers)
  if (annotation(registered.tool, ReviewersOnly)) return false
  if (annotation(registered.tool, LearningOnly)) return audience === "learning"
  if (annotation(registered.tool, AssistantOnly)) return audience === "assistant"
  return true
}

/**
 * HE-34: a server that isn't one of the board's own (a plugin's, docs/plan/15-plugins.md): what it says of itself, and
 * what it offers each run.
 */
export interface DefinedServer {
  /** `serverInfo.name` in `initialize`. */
  readonly title: string
  /** `initialize`'s instructions for run `run`. */
  readonly instructions: (run: RunId) => Effect.Effect<string | null>
  /** Whether run `run` is offered `tool` (`tools/list`). */
  readonly offers: (run: RunId, tool: string) => Effect.Effect<boolean>
  /** Its tools are called without asking. */
  readonly preApproved: boolean
  /** The largest request it takes, in bytes. */
  readonly maxRequestBytes: number
}

export interface McpServersShape {
  /** HE-34: a server of a plugin's, before its tools are added. A name already defined is replaced. */
  readonly define: (server: ServerName, definition: DefinedServer) => Effect.Effect<void>
  /** The servers defined (`define`) that have tools and whose gate (`serveWhen`), if any, says so, in the order they were defined: what launches add to runs. */
  readonly defined: Effect.Effect<ReadonlyArray<{ readonly name: ServerName; readonly preApproved: boolean; readonly tools: ReadonlyArray<string> }>>
  /** Whether the board serves `server`: one of its own, or one defined. */
  readonly known: (server: ServerName) => Effect.Effect<boolean>
  /** A defined server's largest request, in bytes (null for the board's own: the transport's own limit). */
  readonly maxRequestBytes: (server: ServerName) => Effect.Effect<number | null>
  /** Adds tools to a server, after the ones it has (the order `tools/list` shows them in). A name already there is replaced. */
  readonly add: (server: ServerName, tools: ReadonlyArray<RegisteredTool>) => Effect.Effect<void>
  /**
   * 6.10: whether runs get a server is asked of `gate` at each launch (the desktop's: computer use is on and there is a
   * driver). A server with no gate is served once it has tools.
   */
  readonly serveWhen: (server: ServerName, gate: Effect.Effect<boolean>) => Effect.Effect<void>
  /** Whether a run launched now gets the server: it has tools, and its gate (if any) says so. */
  readonly serves: (server: ServerName) => Effect.Effect<boolean>
  /** A server's tool by name. */
  readonly find: (server: ServerName, name: string) => Effect.Effect<RegisteredTool | undefined>
  /**
   * The tools a server offers a run (`tools/list`): a review thread's the reviewers' tools, a learning thread's the
   * learning ones too (`offered`); a defined server's those it offers `run` (all, without one).
   */
  readonly tools: (server: ServerName, audience: ToolAudience, run?: RunId) => Effect.Effect<ReadonlyArray<ListedTool>>
  /** A server's answer to `initialize` for a client that asks for `protocol` (gh's naming the run's GitHub account). */
  readonly initializeResult: (server: ServerName, protocol: string, account?: string | null) => Readonly<Record<string, unknown>>
  /** The answer to a request that calls nothing: `initialize`, `ping`, `tools/list`; anything else but `tools/call` is -32601. */
  readonly answer: (
    server: ServerName,
    audience: ToolAudience,
    request: { readonly id: string | number; readonly method: string; readonly params: unknown },
    account?: string | null,
    /** The run asking: a defined server's instructions and tools are its. */
    run?: RunId,
  ) => Effect.Effect<RpcResponse>
}

export class McpServers extends Context.Service<McpServers, McpServersShape>()("huntaway-server/mcp/McpServers") {
  static readonly layer = Layer.effect(
    McpServers,
    Effect.gen(function* () {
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
        const definition = (yield* Ref.get(definitions)).get(server)
        const mine =
          definition === undefined || run === undefined ? all : yield* Effect.filter(all, (r) => definition.offers(run, r.tool.name), { concurrency: 1 })
        return mine.map((r) => listedOn(server, r.tool))
      })

      const resultOf = (protocol: string, name: string, instructions: string | null) => {
        const result = { protocolVersion: protocol, capabilities: { tools: {} }, serverInfo: { name, version: config.version } }
        return instructions === null ? result : { ...result, instructions }
      }
      const initializeResult = (server: ServerName, protocol: string, account: string | null = null) => {
        if (!isBuiltInServer(server)) return resultOf(protocol, server, null)
        const info = SERVER_INFO[server]
        return resultOf(protocol, info.name, server === "gh" ? ghInstructions(account) : info.instructions)
      }
      /** `initialize`'s answer: a defined server's with its instructions for the run. */
      const initialize = Effect.fnUntraced(function* (server: ServerName, protocol: string, account: string | null, run: RunId | undefined) {
        const definition = (yield* Ref.get(definitions)).get(server)
        if (definition === undefined) return initializeResult(server, protocol, account)
        return resultOf(protocol, definition.title, run === undefined ? null : yield* definition.instructions(run))
      })

      return McpServers.of({
        define: (server, definition) => Ref.update(definitions, (all) => new Map(all).set(server, definition)),
        defined: Effect.gen(function* () {
          const all = yield* Ref.get(registry)
          const defs = yield* Ref.get(definitions)
          const open = yield* Ref.get(gates)
          const served = yield* Effect.filter(
            [...defs].filter(([name]) => (all[name] ?? []).length > 0),
            ([name]) => open[name] ?? Effect.succeed(true),
            { concurrency: 1 },
          )
          return served.map(([name, d]) => ({ name, preApproved: d.preApproved, tools: (all[name] ?? []).map((r) => r.tool.name) }))
        }),
        known: (server) => (isBuiltInServer(server) ? Effect.succeed(true) : Effect.map(Ref.get(definitions), (all) => all.has(server))),
        maxRequestBytes: (server) => Effect.map(Ref.get(definitions), (all) => all.get(server)?.maxRequestBytes ?? null),
        add: (server, added) =>
          Ref.update(registry, (all) => {
            const names = new Set(added.map((r) => r.tool.name))
            return { ...all, [server]: [...(all[server] ?? []).filter((r) => !names.has(r.tool.name)), ...added] }
          }),
        serveWhen: (server, gate) => Ref.update(gates, (all) => ({ ...all, [server]: gate })),
        serves: (server) =>
          Effect.gen(function* () {
            if (((yield* Ref.get(registry))[server] ?? []).length === 0) return false
            const gate = (yield* Ref.get(gates))[server]
            return gate === undefined ? true : yield* gate
          }),
        find,
        tools,
        initializeResult,
        answer: Effect.fn("McpServers.answer")(function* (server, audience, request, account, run) {
          switch (request.method) {
            case "initialize":
              return rpcResult(request.id, yield* initialize(server, askedProtocol(request.params), account ?? null, run))
            case "ping":
              return rpcResult(request.id, {})
            case "tools/list":
              return rpcResult(request.id, { tools: yield* tools(server, audience, run) })
            // Plugins' servers answer these with none (HE-34), as the hosted docs server does.
            case "resources/list":
              return !isBuiltInServer(server)
                ? rpcResult(request.id, { resources: [] })
                : rpcError(request.id, METHOD_NOT_FOUND, `method not found: ${request.method}`)
            case "prompts/list":
              return !isBuiltInServer(server)
                ? rpcResult(request.id, { prompts: [] })
                : rpcError(request.id, METHOD_NOT_FOUND, `method not found: ${request.method}`)
            default:
              return rpcError(request.id, METHOD_NOT_FOUND, `method not found: ${request.method}`)
          }
        }),
      })
    }),
  )

  /**
   * A layer that adds tools and their handlers to a server, built where the handlers' services are: one per area
   * (`McpServers.register("huntaway", Effect.gen(function* () { const tasks = yield* Tasks; return [toolHandler(GetTask,
   * …)] }))`), merged in `Main.ts`. The order of the list is the order runs are shown the tools in.
   */
  static readonly register = <E = never, R = never>(
    server: ServerName,
    tools: ReadonlyArray<RegisteredTool> | Effect.Effect<ReadonlyArray<RegisteredTool>, E, R>,
  ) =>
    // Fresh: every `McpServers` it is built over gets the tools (a test builds its own over the board's).
    Layer.fresh(
      Layer.effectDiscard(
        Effect.gen(function* () {
          const servers = yield* McpServers
          yield* servers.add(server, Effect.isEffect(tools) ? yield* tools : tools)
        }),
      ),
    )
}
