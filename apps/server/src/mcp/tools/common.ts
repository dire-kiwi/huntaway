import { Effect, Option, Schema } from "effect"
import type { Tool } from "effect/ai"
import type { Task } from "@huntaway/contracts"
import { owner } from "../../assistant/trackedList.ts"
import type { ProjectRepo } from "../../projects/ProjectRepo.ts"
import type { TaskRepo } from "../../tasks/TaskRepo.ts"
import { toolHandler } from "../McpServers.ts"
import type { RegisteredTool } from "../McpServers.ts"
import { ownThread, ToolError } from "../tool.ts"
import type { LocalCaller, McpCaller, ToolHandler } from "../tool.ts"
import { opt, optStr, str } from "../toolHelpers.ts"

export const ProfileArg = str("The profile whose board to use (e.g. work), if not your own; must be one that lets your agents in (see list_projects)")
export const optProfile = opt(ProfileArg)

export const TaskRefArg = str("Task id or key like ABC-12; <profile>:ABC-12 for a task on another profile's board whose key is also used elsewhere")

export const PROJECT_ONE = "Project id, key or name (<profile>:<key> for another profile's board); defaults to the current project"
export const optProject = optStr(PROJECT_ONE)

export const Json = Schema.Unknown
export type Json = typeof Json.Type
export type JsonObject = Record<string, unknown>

interface HandledConfig {
  readonly parameters: Schema.Top & { readonly DecodingServices: never }
  readonly success: Schema.Top & { readonly EncodingServices: never }
  readonly failure: Schema.Top
  readonly failureMode: Tool.FailureMode
}

export interface BoardToolOptions {
  readonly keepNulls?: boolean | ReadonlyArray<string>
  readonly prepare?: (args: Readonly<Record<string, unknown>>) => Readonly<Record<string, unknown>>
}

export const boardTool = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: ToolHandler<Tool.Tool<string, Config, unknown>>,
  options: BoardToolOptions = {},
): RegisteredTool => {
  const registered = toolHandler(tool, handle)
  const { keepNulls, prepare } = options
  return {
    ...registered,
    run: (args, caller) => {
      const cleaned =
        keepNulls === true
          ? args
          : Object.fromEntries(Object.entries(args).filter(([k, v]) => v !== null || (Array.isArray(keepNulls) && keepNulls.includes(k))))
      return registered.run(prepare === undefined ? cleaned : prepare(cleaned), caller)
    },
  }
}

export const threadTool = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (params: Tool.Parameters<Tool.Tool<string, Config, unknown>>, caller: LocalCaller) => ReturnType<ToolHandler<Tool.Tool<string, Config, unknown>>>,
  options: BoardToolOptions = {},
): RegisteredTool => boardTool(tool, (params, caller) => Effect.flatMap(ownThread(caller, tool.name), (local) => handle(params, local)), options)

export const given = (v: string | undefined): string | null => (v === undefined || v === "" ? null : v)

export const assistantOwner = (repo: TaskRepo["Service"], caller: LocalCaller, error: string) =>
  Effect.gen(function* () {
    const parent = caller.task.parent_id === null ? null : yield* repo.get(caller.task.parent_id)
    const id = owner(caller.task, parent)
    if (id === null) return yield* ToolError.other(error)
    return id
  })

export type ServiceError =
  | ToolError
  | { readonly _tag: "TaskNotFound" | "ProjectNotFound" | "ProfileNotFound" | "PenNotFound"; readonly id: string }
  | { readonly _tag: "NotFound"; readonly what: string; readonly id: string }
  | { readonly _tag: "Invalid"; readonly reason: string }
  | { readonly _tag: "Conflict" | "SendRefused"; readonly detail: string }
  | { readonly _tag: "NotApproved"; readonly message: string }

const NOT_FOUND = { TaskNotFound: "task", ProjectNotFound: "project", ProfileNotFound: "profile", PenNotFound: "pen" } as const

export const toolErrorOf = (e: ServiceError): ToolError =>
  e._tag === "ToolError"
    ? e
    : e._tag === "NotFound"
      ? ToolError.notFound(`${e.what} ${e.id}`)
      : e._tag === "Invalid"
        ? ToolError.other(e.reason)
        : "detail" in e
          ? ToolError.other(e.detail)
          : e._tag === "NotApproved"
            ? ToolError.other(e.message)
            : ToolError.notFound(`${NOT_FOUND[e._tag]} ${e.id}`)

export const told = <A, E extends ServiceError, R>(self: Effect.Effect<A, E, R>): Effect.Effect<A, ToolError, R> => Effect.mapError(self, toolErrorOf)

export const asker = (caller: McpCaller) => (caller.run === null ? null : { run: caller.run, call_id: caller.call_id })

export const MAX_HOPS = 3
export const nextHops = (caller: McpCaller): number => caller.hops + 1

/** Whether the user turned the limit off in a task's project, or in the one it's the assistant of (HE-173). A task in no project keeps it. */
export const unlimitedHops = (projects: ProjectRepo["Service"], task: Pick<Task, "project_id" | "assistant_project_id">): Effect.Effect<boolean> => {
  const id = task.project_id ?? task.assistant_project_id ?? null
  return id === null ? Effect.succeed(false) : Effect.map(projects.get(id), (found) => Option.isSome(found) && found.value.unlimited_agent_messages === true)
}

/** Past `MAX_HOPS`, in a project that keeps the limit: whoever is asked, it's refused. */
export const heldByOwn = (caller: McpCaller): boolean => nextHops(caller) > MAX_HOPS && !caller.unlimited_hops

/** Whether the limit keeps a caller from waking `task`'s agent: past `MAX_HOPS`, unless both their projects have it off. */
export const heldByHops = (projects: ProjectRepo["Service"], caller: McpCaller, task: Parameters<typeof unlimitedHops>[1]): Effect.Effect<boolean> =>
  nextHops(caller) <= MAX_HOPS || heldByOwn(caller) ? Effect.succeed(heldByOwn(caller)) : Effect.map(unlimitedHops(projects, task), (unlimited) => !unlimited)

export const tooManyHops = (what: string) =>
  `${what}: agents have been waking one another without the user (by messages or tasks they start) ${MAX_HOPS} times in a row, ` +
  "as many as the board lets go. Stop messaging other tasks' agents and report to the user instead: say what you'd have sent and to whom, " +
  "with request_user_input if you need their answer."
