import { Cause, Clock, Context, DateTime, Deferred, Effect, FiberSet, Layer, Option, Ref, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import type { SqlError } from "effect/sql"
import { CallId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { PermissionMode, RemoteToolCall, Task, ToolOutcome } from "@huntaway/contracts"
import { blockedReason } from "@huntaway/shared"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { codexResponse, toolAnswer } from "../agents/codex/requests.ts"
import { ASKS_ITSELF } from "../agents/rules.ts"
import { toJson } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { RunDir } from "../runs/RunDir.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { makeAcross } from "./acrossHosts.ts"
import { callResult, mcpResponseLine, rpcResult, SavedControlCall } from "./jsonrpc.ts"
import type { RpcId } from "./jsonrpc.ts"
import { CONTROL_PREFIX, McpCallRepo } from "./McpCallRepo.ts"
import type { NewCall, OpenCall } from "./McpCallRepo.ts"
import { McpHooks } from "./McpHooks.ts"
import { McpServers } from "./McpServers.ts"
import type { RegisteredTool } from "./McpServers.ts"
import { grants } from "./resolve.ts"
import { unlimitedHops } from "./tools/common.ts"
import {
  annotation,
  ApprovalKind,
  AssistantOnly,
  BOARD_SERVER,
  checkArgs,
  ForPlanning,
  ForReviewers,
  onlyOnItsHost,
  Rerunnable,
  THREAD_TOOLS,
  ToolError,
  ToolResult,
} from "./tool.ts"
import type { LocalCaller, McpCaller, ServerName } from "./tool.ts"

export const KEEP_CALLS = "1 hour"
export const PRUNE_BATCH = 1000

export interface ControlAnswer {
  readonly request_id: string
  readonly rpc_id: RpcId
  readonly codex?: boolean | undefined
}
export interface CallInput {
  readonly call_id: CallId
  readonly run: RunId
  readonly server: ServerName
  readonly tool: string
  readonly args: unknown
  readonly answer?: ControlAnswer | undefined
  readonly from?: Pick<UpCallInput, "host" | "profile" | "hops" | "unlimited_hops"> | undefined
}
export interface UpCallInput {
  readonly host: string
  readonly call_id: string
  readonly profile: string
  readonly tool: string
  readonly args: unknown
  readonly hops: number
  readonly unlimited_hops: boolean
}

export const upRun = (host: string) => RunId.make(`up:${host}`)
export const upCallId = (host: string, call: string) => CallId.make(`up:${host}:${call}`)
export const controlCallId = (run: RunId, request: string) => CallId.make(`${CONTROL_PREFIX}${run}:${request}`)
export const RUN_ENDED = (tool: string) => `This run has ended on the board, so its ${tool} call wasn't run. Stop here: the board no longer follows this run.`
export const interrupted = (server: ServerName, tool: string) =>
  `This ${tool} call was interrupted (the board's server restarted while it ran), so it isn't run again: it may or may not have ` +
  (server === BOARD_SERVER
    ? "taken effect. Check (with get_task or list_tasks, say) before you call it again."
    : "taken effect. Check before you call it again.")

const sqlMessage = (e: SqlError.SqlError) => {
  const said: Array<string> = []
  for (let at: unknown = e; at instanceof Error; at = at.cause) if (!said.includes(at.message)) said.push(at.message)
  return said.join(": ")
}
const unrecorded = (tool: string, e: SqlError.SqlError) => `The board couldn't record this ${tool} call, so it wasn't run (call it again): ${sqlMessage(e)}`

const JsonText = Schema.fromJsonString(Schema.Unknown)
const SavedJson = Schema.fromJsonString(SavedControlCall)
const jsonOrNull = (value: unknown) => Option.getOrNull(Schema.encodeOption(JsonText)(value))
const stored = (row: { readonly result: string | null; readonly error: string | null }) =>
  row.error !== null
    ? Effect.succeed(ToolResult.err(row.error))
    : row.result === null
      ? Effect.succeed(ToolResult.ok(null))
      : Schema.decodeEffect(JsonText)(row.result).pipe(
          Effect.map(ToolResult.ok),
          Effect.orElseSucceed(() => ToolResult.ok(null)),
        )
const outcomeOf = (result: ToolResult): ToolOutcome =>
  result._tag === "Ok" ? { _tag: "Ok", value: result.value } : { _tag: "Err", message: result.message, not_found: result.notFound === true }

export class ToolCalls extends Context.Service<ToolCalls>()("huntaway-server/mcp/ToolCalls", {
  make: Effect.gen(function* () {
    const repo = yield* McpCallRepo
    const telemetry = yield* Telemetry
    const servers = yield* McpServers
    const hooks = yield* McpHooks
    const runs = yield* RunRepo
    const dirs = yield* RunDir
    const tasks = yield* TaskRepo
    const profiles = yield* ProfileRepo
    const projects = yield* ProjectRepo
    const settings = yield* HostSettings
    const rules = yield* ApprovalRules
    const { hostName } = yield* Identity
    const random = yield* SecureRandom.SecureRandom
    const across = yield* makeAcross
    const running = yield* Ref.make<ReadonlyMap<CallId, Deferred.Deferred<ToolResult>>>(new Map())
    const cancelled = yield* Ref.make<ReadonlySet<CallId>>(new Set())
    const fibers = yield* FiberSet.make()

    const modeOf = Effect.fnUntraced(function* (task: Task): Effect.fn.Return<PermissionMode> {
      if (task.permission_mode !== null) return task.permission_mode
      const project = task.project_id === null ? Option.none() : yield* projects.get(task.project_id)
      if (Option.isSome(project) && project.value.permission_mode !== null) return project.value.permission_mode
      return (yield* settings.get).default_permission_mode ?? "default"
    })

    const checkRules = (caller: LocalCaller, tool: string, args: unknown) =>
      Effect.flatMap(rules.decideBoardTool(caller.task, tool), (found): Effect.Effect<void, ToolError> => {
        if (found === null || found.rule.decision === "allow" || (found.rule.decision === "ask" && ASKS_ITSELF.includes(tool))) return Effect.void
        const { name, rule } = found
        if (rule.decision === "never") {
          return rules
            .record({ task: caller.task, tool: name, input: args, rule: { tool: rule.tool, decision: "never" }, result: { outcome: "blocked", by: "rule" } })
            .pipe(Effect.andThen(Effect.fail(ToolError.other(blockedReason(rule.tool)))))
        }
        return Effect.asVoid(hooks.askRule(caller, name, args, rule))
      })

    const gated = Effect.fnUntraced(function* (input: CallInput, registered: RegisteredTool | undefined) {
      const { tool, server } = input
      const args = registered === undefined ? {} : yield* checkArgs(tool, registered.args, input.args)
      const run = yield* runs.get(input.run)
      if (Option.isNone(run)) return yield* ToolError.other("unknown run")
      if (!run.value.isLive) return yield* ToolError.other(RUN_ENDED(tool))
      const task = yield* tasks.get(run.value.task_id)
      if (task === null) return yield* ToolError.other("unknown task")
      const profile = yield* profiles.get(task.profile_id)
      if (Option.isNone(profile)) return yield* ToolError.other("unknown profile")
      if (registered === undefined) return yield* ToolError.other(`unknown tool ${tool}`)
      const caller: LocalCaller = {
        call_id: input.call_id,
        server,
        run: run.value,
        task,
        profile: profile.value,
        mode: yield* modeOf(task),
        hops: run.value.hops,
        unlimited_hops: yield* unlimitedHops(projects, task),
      }
      if (server === BOARD_SERVER) {
        if (task.kind === "review" && !annotation(registered.tool, ForReviewers))
          return yield* ToolError.other(`${tool} isn't available to reviewers: they can only read the board and submit_review`)
        if (annotation(registered.tool, AssistantOnly) && !(task.kind === "task" && (task.task_type === "assistant" || task.task_type === "routine")))
          return yield* ToolError.other(
            `${tool} is only available to the profile's assistant. Ask the assistant (or the user) for any board or project configuration changes.`,
          )
        if (caller.mode === "plan" && !annotation(registered.tool, ForPlanning))
          return yield* ToolError.other(
            `${tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only read the board, wait and request_user_input`,
          )
        if (tool !== "wait") yield* hooks.callMade(caller)
        if (tool !== "request_user_input") yield* checkRules(caller, tool, args)
        if (!THREAD_TOOLS.includes(tool)) return yield* across.run({ caller, tool, args, local: (a) => registered.run(a, caller), from: null, upById: true })
      }
      return yield* registered.run(args, caller)
    })

    const remoteCaller = Effect.fnUntraced(function* (
      name: string,
      call_id: CallId,
      { hops, unlimited_hops }: Pick<McpCaller, "hops" | "unlimited_hops">,
    ): Effect.fn.Return<McpCaller, ToolError> {
      const all = yield* profiles.list
      const own = all.find((p) => p.name === name)
      if (own === undefined && !all.some((p) => grants(p, name)))
        return yield* ToolError.notFound(`not found: ${hostName} has no profile named ${name}, and no profile there lets its agents in`)
      return { call_id, server: BOARD_SERVER, run: null, task: null, profile: own ?? { id: null, name }, mode: "default", hops, unlimited_hops }
    })

    const remoteTool = Effect.fnUntraced(function* (tool: string, given: unknown) {
      if (THREAD_TOOLS.includes(tool)) return yield* ToolError.other(onlyOnItsHost(tool))
      const registered = yield* servers.find(BOARD_SERVER, tool)
      if (registered === undefined) return yield* ToolError.other(`unknown tool ${tool}`)
      return { registered, args: yield* checkArgs(tool, registered.args, given) }
    })

    const upGated = Effect.fnUntraced(function* (input: CallInput, from: NonNullable<CallInput["from"]>) {
      const { registered, args } = yield* remoteTool(input.tool, input.args)
      const caller = yield* remoteCaller(from.profile, input.call_id, from)
      return yield* across.run({ caller, tool: input.tool, args, local: (a) => registered.run(a, caller), from: from.host, upById: true })
    })

    const outcome = (input: CallInput, registered: RegisteredTool | undefined) =>
      (input.from === undefined ? gated(input, registered) : upGated(input, input.from)).pipe(
        Effect.map(ToolResult.ok),
        Effect.catchTag("ToolError", (e) => Effect.succeed(ToolResult.err(e.message, e.notFound))),
        Effect.catchCauseIf(
          (cause) => !Cause.hasInterruptsOnly(cause),
          (cause) =>
            Effect.logError(`call ${input.call_id} (${input.tool}) failed`, cause).pipe(
              Effect.as(ToolResult.err(`The board failed running ${input.tool}: ${Cause.pretty(cause).split("\n")[0] ?? "unknown error"}`)),
            ),
        ),
      )

    const rerunnable = Effect.fnUntraced(function* (id: CallId, registered: RegisteredTool | undefined) {
      const ruled = yield* repo.ruledPrompt(id)
      if (Option.isSome(ruled) && ruled.value !== "allowed") return true
      if (registered === undefined) return false
      if (annotation(registered.tool, Rerunnable)) return true
      const kind = annotation(registered.tool, ApprovalKind)
      if (kind === null) return false
      const asked = yield* repo.approval(id, kind)
      return Option.isSome(asked) && asked.value !== "allowed"
    })

    const answer = Effect.fnUntraced(function* (input: CallInput, result: ToolResult) {
      const to = input.answer
      if (to === undefined || (yield* Ref.get(cancelled)).has(input.call_id)) return
      const line =
        to.codex === true
          ? yield* codexResponse(to.rpc_id, { result: toolAnswer(yield* callResult(result)) })
          : yield* mcpResponseLine(to.request_id, rpcResult(to.rpc_id, yield* callResult(result)))
      const sent = yield* dirs
        .appendInput(input.run, line)
        .pipe(Effect.catch((e) => Effect.logWarning(`run=${input.run} answering its ${to.request_id}: ${e.reason}`).pipe(Effect.as(true))))
      if (!sent) yield* Effect.logWarning(`run=${input.run} the agent no longer takes input, so its ${to.request_id} wasn't answered`)
    })

    const finish = (record: NewCall, result: ToolResult) =>
      repo
        .finish(record, result._tag === "Ok" ? { result: jsonOrNull(result.value), error: null } : { result: null, error: result.message })
        .pipe(Effect.catch((e) => Effect.logError(`recording the result of call ${record.id} (${record.tool}): ${e.message}`)))

    const execute = (input: CallInput, done: Deferred.Deferred<ToolResult>) => {
      let result: ToolResult | undefined
      return Effect.gen(function* () {
        const registered = yield* servers.find(input.server, input.tool)
        const run = yield* runs.get(input.run)
        const saved =
          input.answer === undefined
            ? input.args
            : {
                request_id: input.answer.request_id,
                rpc_id: input.answer.rpc_id,
                arguments: input.args ?? null,
                ...(input.answer.codex === true ? { codex: true } : {}),
              }
        const record: NewCall = {
          id: input.call_id,
          run_id: input.run,
          task_id: Option.match(run, { onNone: () => "", onSome: (r) => r.task_id }),
          tool: input.tool,
          args: yield* toJson(saved ?? null),
          created_at: Timestamp.make(DateTime.formatIso(yield* DateTime.now)),
        }
        const before = yield* Effect.result(repo.find(input.call_id))
        if (before._tag === "Failure") {
          result = ToolResult.err(unrecorded(input.tool, before.failure))
          return yield* answer(input, result)
        }
        if (Option.isSome(before.success)) {
          const row = before.success.value
          if (row.status === "done") {
            result = yield* stored(row)
            return yield* Effect.void
          }
          if (!(yield* rerunnable(input.call_id, registered))) {
            result = ToolResult.err(interrupted(input.server, input.tool))
            yield* answer(input, result)
            return yield* finish(record, result)
          }
          yield* Effect.logInfo(`run=${input.run} carrying on with call ${input.call_id} (${input.tool})`)
        }
        const began = yield* Effect.result(repo.begin(record))
        if (began._tag === "Failure") {
          result = ToolResult.err(unrecorded(input.tool, began.failure))
          return yield* answer(input, result)
        }
        const t0 = yield* Clock.currentTimeMillis
        const ran = yield* outcome(input, registered)
        result = ran
        yield* answer(input, ran)
        yield* finish(record, ran)
        if (record.task_id !== "" && (yield* telemetry.beganSince(record.created_at))) {
          yield* telemetry.taskEvent(TaskId.make(record.task_id), {
            event: "board_tool",
            run_id: input.run,
            tool: input.tool,
            status: ran._tag === "Ok" ? "ok" : "error",
            duration_ms: (yield* Clock.currentTimeMillis) - t0,
          })
        }
        return yield* Effect.void
      }).pipe(
        Effect.ensuring(
          Effect.suspend(() =>
            Effect.andThen(
              Effect.all(
                [
                  Ref.update(running, (all) => new Map([...all].filter(([k]) => k !== input.call_id))),
                  Ref.update(cancelled, (all) => new Set([...all].filter((k) => k !== input.call_id))),
                ],
                { concurrency: 1, discard: true },
              ),
              result === undefined ? Deferred.interrupt(done) : Deferred.succeed(done, result),
            ),
          ),
        ),
        Effect.annotateLogs({ module: "mcp" }),
      )
    }

    const call = Effect.fn("ToolCalls.call")(function* (input: CallInput) {
      const mine = yield* Deferred.make<ToolResult>()
      const first = yield* Effect.uninterruptible(
        Effect.gen(function* () {
          const found = yield* Ref.modify(
            running,
            (all): readonly [Deferred.Deferred<ToolResult> | undefined, ReadonlyMap<CallId, Deferred.Deferred<ToolResult>>] => {
              const taken = all.get(input.call_id)
              return taken === undefined ? [undefined, new Map([...all, [input.call_id, mine]])] : [taken, all]
            },
          )
          if (found === undefined) yield* FiberSet.run(fibers, Effect.interruptible(execute(input, mine)))
          return found
        }),
      )
      return yield* Deferred.await(first ?? mine)
    })

    const resumeOne = (open: OpenCall) =>
      Schema.decodeEffect(SavedJson)(open.args).pipe(
        Effect.flatMap((saved) =>
          FiberSet.run(
            fibers,
            call({
              call_id: open.id,
              run: open.run_id,
              server: BOARD_SERVER,
              tool: open.tool,
              args: saved.arguments ?? null,
              answer: { request_id: saved.request_id, rpc_id: saved.rpc_id, ...(saved.codex === undefined ? {} : { codex: true }) },
            }),
          ).pipe(Effect.asVoid),
        ),
        Effect.catch((e) => Effect.logWarning(`call ${open.id} can't be taken up again: ${e.message}`)),
      )

    const prune = Effect.gen(function* () {
      const before = Timestamp.make(DateTime.formatIso(DateTime.subtract(yield* DateTime.now, { hours: 1 })))
      let total = 0
      while (true) {
        const n = yield* repo.prune(before, PRUNE_BATCH)
        total += n
        if (n < PRUNE_BATCH) return total
      }
    })

    yield* prune.pipe(
      Effect.tap((n) => (n > 0 ? Effect.logInfo(`removed ${n} board calls`) : Effect.void)),
      Effect.catchCause((cause) => Effect.logWarning("pruning board calls failed", cause)),
      Effect.repeat(Schedule.spaced(KEEP_CALLS)),
      Effect.annotateLogs({ module: "mcp" }),
      Effect.forkScoped,
    )

    return {
      call,
      remote: Effect.fn("ToolCalls.remote")(function* (input: RemoteToolCall) {
        const ran = yield* Effect.gen(function* () {
          const { registered, args } = yield* remoteTool(input.tool, input.args)
          const caller = yield* remoteCaller(input.profile, CallId.make(input.call_id ?? (yield* random.uuidV4())), {
            hops: input.hops ?? 0,
            unlimited_hops: input.unlimited_hops ?? false,
          })
          return yield* registered.run(args, caller).pipe(Effect.mapError((e) => (e.notFound ? ToolError.notFound(`not found: ${e.message}`) : e)))
        }).pipe(Effect.result)
        return outcomeOf(ran._tag === "Success" ? ToolResult.ok(ran.success) : ToolResult.err(ran.failure.message, ran.failure.notFound))
      }),
      upCall: Effect.fn("ToolCalls.upCall")(function* (input: UpCallInput) {
        return outcomeOf(
          yield* call({
            call_id: upCallId(input.host, input.call_id),
            run: upRun(input.host),
            server: BOARD_SERVER,
            tool: input.tool,
            args: input.args,
            from: input,
          }),
        )
      }),
      cancel: Effect.fn("ToolCalls.cancel")(function* (run: RunId, id: CallId) {
        if (!(yield* Ref.get(running)).has(id)) return
        yield* Ref.update(cancelled, (all) => new Set([...all, id]))
        const row = yield* runs.get(run)
        if (Option.isSome(row)) yield* hooks.cancelled(row.value, id)
      }),
      isRunning: (id: CallId) => Effect.map(Ref.get(running), (all) => all.has(id)),
      resume: Effect.flatMap(repo.openOnOutput(), (open) => Effect.forEach(open, resumeOne, { concurrency: 1, discard: true })).pipe(
        Effect.withSpan("ToolCalls.resume"),
        Effect.annotateLogs({ module: "mcp" }),
      ),
      prune,
    }
  }),
}) {
  static readonly layer = Layer.effect(ToolCalls, ToolCalls.make)
}
