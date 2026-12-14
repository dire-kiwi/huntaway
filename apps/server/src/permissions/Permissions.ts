import {
  Context,
  DateTime,
  Deferred,
  Effect,
  FileSystem,
  FiberSet,
  Layer,
  Option,
  Predicate,
  Ref,
  Result,
  Schedule,
  Schema,
  Stream,
  SubscriptionRef,
} from "effect"
import { SecureRandom } from "effect/crypto"
import { Approval, Invalid, RequestId, threadKindOf, Timestamp } from "@huntaway/contracts"
import type {
  AnsweredBy,
  PendingPermission,
  PermissionAnswer,
  PermissionMode,
  ProfileId,
  RunId,
  Task,
  TaskId,
  ThreadMetadata,
  ThreadRequest,
} from "@huntaway/contracts"
import { blockedReason } from "@huntaway/shared"
import type { Rule } from "@huntaway/shared"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { isApprovedMcp } from "../agents/acp/spec.ts"
import { requestForPrompt } from "../agents/claude/requests.ts"
import { emptyState, stateFromItems } from "../agents/claude/state.ts"
import { field, strField } from "../agents/codex/items.ts"
import { promptAnswer, requestId as codexRequestId } from "../agents/codex/requests.ts"
import type { Classified, CodexAsk, CodexRequest } from "../agents/codex/requests.ts"
import { ASKS_ITSELF, BOARD_SERVER, boardRule } from "../agents/rules.ts"
import { Actor, Changes } from "../platform/Changes.ts"
import type { Change } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp, toJson } from "../platform/columns.ts"
import { keepPlanningLate, keepPlanningNote, planApprovedLate } from "../prompts/planAnswer.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { AgentRequests } from "../runs/AgentRequests.ts"
import type { ControlRequest } from "../runs/AgentRequests.ts"
import type { Run } from "../runs/Run.ts"
import { RunDir } from "../runs/RunDir.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { deriveColumns } from "../tasks/decide.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { WriteNo } from "../threads/model.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import { PermissionRepo } from "./PermissionRepo.ts"
import type { ExpireScope, PromptRow, PromptStatus } from "./PermissionRepo.ts"
import {
  allow,
  approvalQuestion,
  checkAnswers,
  decisionIn,
  DENIED,
  deny,
  DONT_ASK_DENIAL,
  EDIT_REFUSED,
  EXIT_PLAN,
  EXPIRED,
  EXPIRED_UNANSWERED,
  isQuestion,
  lateAnswers,
  metadataOf,
  modeAfterPlan,
  onlyTheUser,
  reason,
  shownAnswers,
  shownKind,
  SKIPPED,
  skippedByMessage,
  toolAnswers,
  withModelEffort,
} from "./prompts.ts"
import type { Decision, PromptKind } from "./prompts.ts"

export { DONT_ASK_DENIAL, EXPIRED, EXPIRED_UNANSWERED, SKIPPED } from "./prompts.ts"
export type { Decision } from "./prompts.ts"
export type { ExpireScope } from "./PermissionRepo.ts"

export class PromptNotFound extends Schema.TaggedError<PromptNotFound, { readonly brand: unique symbol }>()("PromptNotFound", { id: Schema.String }) {}
export class PromptNotPending extends Schema.TaggedError<PromptNotPending, { readonly brand: unique symbol }>()("PromptNotPending", { id: Schema.String }) {}
export class PromptMovedOn extends Schema.TaggedError<PromptMovedOn, { readonly brand: unique symbol }>()("PromptMovedOn", { id: Schema.String }) {}

export const SWEEP_EVERY = "15 seconds"
export const promptCallId = (run: RunId, request: string) => `stdio:${run}:${request}`
export type CodexPrompt = Extract<Classified, { readonly _tag: "Prompt" }>

export interface ToolUse {
  readonly tool_name: string
  readonly input: unknown
  readonly tool_use_id: string | null
  readonly codex?: CodexAsk | undefined
  readonly acp?: boolean | undefined
  readonly preApproved?: boolean | undefined
}

export interface Asker {
  readonly run: Run
  readonly call_id: string
  readonly control_id?: string | undefined
}

const decodeCodexAsk = Schema.decodeUnknownOption(
  Schema.Struct({ id: Schema.Union([Schema.String, Schema.Finite]), method: Schema.String, permissions: Schema.optional(Schema.Unknown) }),
)
const decodeJson = Schema.decodeOption(Schema.fromJsonString(Schema.Unknown))
const parsed = (text: string): unknown => Option.getOrElse(decodeJson(text), () => text)
const decodeApproval = Schema.decodeUnknownOption(Approval)
const OWN_FOLDER: ReadonlySet<string> = new Set(["Scratch", "Assistant", "PensRoot", "Pen", "Learning", "Document"])
const WRITES: ReadonlySet<string> = new Set(["Write", "Edit", "MultiEdit", "NotebookEdit"])

type Waiters = ReadonlyMap<RequestId, { readonly task: TaskId; readonly call: string | null; readonly waiting: ReadonlyArray<Deferred.Deferred<void>> }>

const approvalOf = (row: PromptRow): Option.Option<Approval> =>
  row.kind === "tool"
    ? Option.none()
    : decodeApproval({
        request_id: row.id,
        status: row.status,
        note: row.note,
        task_id: row.task_id,
        created_at: row.created_at,
        kind: shownKind(row.kind, parsed(row.input)),
        tool_name: row.tool_name,
        input: parsed(row.input),
      })

const resolvedPath = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, path: string) {
  const rest: Array<string> = []
  let existing = path.length > 1 ? path.replace(/\/+$/, "") : path
  while (true) {
    const real = yield* Effect.result(fs.realPath(existing))
    if (Result.isSuccess(real)) return [real.success, ...rest.toReversed()].join("/").replace(/\/+/g, "/")
    if (Result.isSuccess(yield* Effect.result(fs.readLink(existing)))) return null
    const cut = existing.lastIndexOf("/")
    if (cut <= 0 || existing === "/") return null
    rest.push(existing.slice(cut + 1))
    existing = existing.slice(0, cut)
  }
})

const writesOwnFolder = Effect.fnUntraced(function* (
  fs: FileSystem.FileSystem,
  dataDir: { readonly root: string; readonly documents: (task: TaskId) => string },
  task: Task,
  tool: string,
  input: unknown,
) {
  if (task.kind !== "task" || !(task.labels.length > 0 || OWN_FOLDER.has(threadKindOf(task)._tag)) || !WRITES.has(tool)) return false
  const file = Predicate.isObject(input) ? (input["file_path"] ?? input["notebook_path"]) : undefined
  if (typeof file !== "string" || !file.startsWith("/") || file.split("/").includes("..")) return false
  const f = yield* resolvedPath(fs, file)
  if (f === null) return false
  const ws =
    (task.task_type === "assistant" || task.task_type === "routine") && task.work_dir !== null
      ? task.work_dir.startsWith("/")
        ? task.work_dir
        : `${dataDir.root}/${task.work_dir}`
      : null
  for (const own of [dataDir.documents(task.id), ...(ws === null ? [] : [ws])]) {
    const d = yield* resolvedPath(fs, own)
    if (d !== null && (f === d || f.startsWith(d.endsWith("/") ? d : `${d}/`))) return true
  }
  return false
})

const wakeAll = (list: ReadonlyArray<Deferred.Deferred<void>>) => Effect.forEach(list, (d) => Deferred.succeed(d, undefined), { concurrency: 1, discard: true })
const withoutOne = <K>(set: ReadonlySet<K>, key: K): ReadonlySet<K> => new Set([...set].filter((k) => k !== key))

export type PermissionsShape = Context.Service.Shape<typeof Permissions>

export class Permissions extends Context.Service<Permissions>()("huntaway-server/permissions/Permissions", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* PermissionRepo
    const threads = yield* Threads
    const store = yield* ThreadStore
    const readers = yield* ThreadReaders
    const tasks = yield* TaskRepo
    const events = yield* Events
    const changes = yield* Changes
    const runRepo = yield* RunRepo
    const dirs = yield* RunDir
    const runs = yield* Runs
    const rules = yield* ApprovalRules
    const projects = yield* ProjectRepo
    const settings = yield* HostSettings
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const requests = yield* AgentRequests
    const waiters = yield* SubscriptionRef.make<Waiters>(new Map())
    const inflight = yield* SubscriptionRef.make<ReadonlySet<string>>(new Set())
    const cancelled = yield* Ref.make<ReadonlySet<string>>(new Set())
    const background = yield* FiberSet.make()

    const inherited = Effect.fnUntraced(function* (task: Task) {
      const project = task.project_id === null ? Option.none() : yield* projects.get(task.project_id)
      return Option.isSome(project) && project.value.permission_mode !== null
        ? project.value.permission_mode
        : ((yield* settings.get).default_permission_mode ?? ("default" satisfies PermissionMode))
    })
    const modeOf = Effect.fnUntraced(function* (task: Task) {
      return task.permission_mode ?? (yield* inherited(task))
    })

    const writeTask = Effect.fnUntraced(function* (id: TaskId, decideFn: (task: Task) => TaskColumns | null, cause: Actor) {
      const before = yield* tasks.get(id)
      const columns = before === null ? null : decideFn(before)
      if (before === null || columns === null || Object.keys(columns).length === 0) return null
      const at = yield* nowTimestamp
      yield* tasks.write(id, deriveColumns(before, columns, at), at)
      const after = yield* tasks.get(id)
      if (after !== null) yield* events.emit({ type: "task", task: after })
      return { _tag: "TaskChanged", before, after, cause } satisfies Change
    })
    const offer = (made: ReadonlyArray<Change | null>) =>
      Effect.forEach(made, (c) => (c === null ? Effect.void : changes.offer(c)), { concurrency: 1, discard: true })

    const backToWork = (task: TaskId, cause: Actor) =>
      Effect.flatMap(repo.anyPending(task), (still) =>
        still
          ? Effect.succeed(null)
          : writeTask(
              task,
              (t) => (t.running ? { attention_reason: null, ...(t.kind === "task" ? { status: t.merging ? "ready_for_merge" : "in_progress" } : {}) } : null),
              cause,
            ),
      )

    const approvalChanged = (row: PromptRow, open: boolean) =>
      row.kind === "tool" ? Effect.void : events.emit({ type: "approval", request_id: row.id, approval: open ? Option.getOrNull(approvalOf(row)) : null })

    const rewrite = Effect.fnUntraced(function* (row: PromptRow, resolution: ThreadRequest["resolution"], extra: ThreadMetadata = {}) {
      const found = yield* store.request(row.task_id, row.id)
      if (found === null) return
      const input = parsed(row.input)
      const was = found.request
      const metadata: ThreadMetadata = { ...was.metadata, ...metadataOf(row, was.type, input), ...extra }
      const next: ThreadRequest =
        was.type === "permission"
          ? { ...was, input, metadata, ...(resolution === undefined ? {} : { resolution }) }
          : { ...was, metadata, ...(resolution === undefined ? {} : { resolution }) }
      yield* threads.appendFromAgent(row.task_id, [{ type: "request.opened", request: next }]).pipe(Effect.ignore)
    })

    const register = (id: RequestId, task: TaskId, call: string | null, d: Deferred.Deferred<void>) =>
      SubscriptionRef.update(waiters, (all) => new Map(all).set(id, { task, call, waiting: [...(all.get(id)?.waiting ?? []), d] }))
    const unregister = (id: RequestId, d: Deferred.Deferred<void>) =>
      SubscriptionRef.update(waiters, (all) => {
        const had = all.get(id)
        if (had === undefined) return all
        const next = new Map(all)
        const waiting = had.waiting.filter((x) => x !== d)
        if (waiting.length === 0) next.delete(id)
        else next.set(id, { ...had, waiting })
        return next
      })
    const wake = (id: RequestId) => Effect.flatMap(SubscriptionRef.get(waiters), (all) => wakeAll(all.get(id)?.waiting ?? []))
    const wakeTask = (task: TaskId) =>
      Effect.flatMap(SubscriptionRef.get(waiters), (all) => wakeAll([...all.values()].filter((w) => w.task === task).flatMap((w) => w.waiting)))

    const decision = Effect.fnUntraced(function* (id: RequestId, task: TaskId, call: string | null) {
      while (true) {
        const woken = yield* Deferred.make<void>()
        const settled = yield* Effect.gen(function* () {
          yield* register(id, task, call, woken)
          const row = yield* repo.get(id)
          if (Option.isNone(row)) return { done: EXPIRED }
          if (row.value.status === "allowed") return { done: null }
          if (row.value.status !== "pending") return { done: row.value.note ?? DENIED }
          yield* Deferred.await(woken)
          return null
        }).pipe(Effect.ensuring(unregister(id, woken)))
        if (settled !== null) return settled.done
      }
    })

    const allowed = Effect.fnUntraced(function* (id: RequestId) {
      const row = yield* repo.get(id)
      if (Option.isNone(row)) return deny(EXPIRED)
      const input = parsed(row.value.input)
      if (row.value.tool_name !== EXIT_PLAN) return allow(input)
      const task = yield* tasks.get(row.value.task_id)
      const mode = task === null ? null : yield* modeOf(task)
      return mode === "acceptEdits" || mode === "auto"
        ? ({ behavior: "allow", updatedInput: input ?? null, updatedPermissions: [{ type: "setMode", mode, destination: "session" }] } satisfies Decision)
        : allow(input)
    })

    const expiry = Effect.fnUntraced(function* (task: Task, run: Run) {
      const held = yield* rules.forTask(task)
      if (held === null || held.expiry_minutes <= 0 || run.write_no === null) return null
      const turn = yield* readers.userMessage(task.id, WriteNo.make(run.write_no))
      return turn?.routine === true ? Timestamp.make(DateTime.formatIso(DateTime.add(yield* DateTime.now, { minutes: held.expiry_minutes }))) : null
    })

    const translatorState = Effect.fnUntraced(function* (task: TaskId) {
      const stored = yield* threads.stored(task).pipe(Effect.orElseSucceed(() => ({ entries: [], requests: [], seq: 0 })))
      if (stored.entries.length === 0 && stored.requests.length === 0) return emptyState
      const metas = new Map(stored.entries.map((e) => [e.item.id, e.meta] as const))
      return stateFromItems(
        stored.entries.map((e) => e.item),
        stored.requests,
        (id) => metas.get(id),
      )
    })

    interface Raise {
      readonly asker: Asker
      readonly task: Task
      readonly kind: PromptKind
      readonly tool: string
      readonly input: unknown
      readonly toolUseId: string | null
      readonly attention: string
      readonly rule: Rule | null
      readonly logged: string
      readonly codex?: CodexAsk | undefined
      readonly acp?: boolean | undefined
    }

    const raise = Effect.fnUntraced(function* (r: Raise) {
      const existing = yield* repo.byCall(r.asker.call_id, r.tool)
      if (Option.isSome(existing)) return Result.succeed(existing.value.id)
      const latest = yield* runRepo.latest(r.task.id)
      if (!r.asker.run.isLive || Option.isNone(latest) || latest.value.id !== r.asker.run.id || !latest.value.isLive)
        return Result.fail("this call's run has ended on the board")
      const id = RequestId.make(yield* random.uuidV4().pipe(Effect.orDie))
      const [expires, state, created, input] = [
        yield* expiry(r.task, r.asker.run),
        yield* translatorState(r.task.id),
        yield* nowTimestamp,
        yield* toJson(r.input ?? null),
      ]
      const { request } = requestForPrompt(state, {
        id,
        tool_name: r.tool,
        input: r.input,
        tool_use_id: r.toolUseId ?? undefined,
        kind: r.kind,
        created_at: created,
      })
      const done = yield* db.tx(
        Effect.gen(function* () {
          const base: Omit<PromptRow, "write_no"> = {
            id,
            task_id: r.task.id,
            tool_name: r.tool,
            input,
            status: "pending",
            kind: r.kind,
            call_id: r.asker.call_id,
            note: null,
            expires_at: expires,
            rule: r.rule?.tool ?? null,
            created_at: created,
            run_id: r.asker.run.id,
            control_id: r.asker.control_id ?? null,
            answered: false,
          }
          const shown = request ?? ({ id, type: "permission", kind: "other", name: r.tool, input: r.input ?? {}, created_at: created } satisfies ThreadRequest)
          const { writeNo } = yield* threads.writeFromAgent(r.task.id, (n) => ({
            events: [
              {
                type: "request.opened",
                request: {
                  ...shown,
                  metadata: {
                    ...metadataOf({ ...base, write_no: n }, shown.type, r.input),
                    tool_use_id: r.toolUseId,
                    ...(r.codex === undefined ? {} : { codex: r.codex }),
                    ...(r.acp === true ? { agent: "acp" } : {}),
                  },
                },
              },
            ],
          }))
          const row: PromptRow = { ...base, write_no: writeNo }
          yield* repo.insert(row)
          if (r.rule !== null)
            yield* rules.record({ task: r.task, tool: r.logged, input: r.input, rule: { tool: r.rule.tool, decision: "ask" }, result: { request: id } })
          yield* approvalChanged(row, true)
          return yield* writeTask(
            r.task.id,
            (t) => ({ attention_reason: r.attention, ...(t.kind === "task" ? { status: "needs_attention" } : {}) }),
            Actor.board,
          )
        }),
      )
      yield* offer([done])
      return Result.succeed(id)
    })

    const askUser = Effect.fnUntraced(function* (r: Raise) {
      const raised = yield* raise(r).pipe(Effect.catchTag("TaskNotFound", () => Effect.succeed(Result.fail(EXPIRED))))
      if (Result.isFailure(raised)) return { decision: deny(raised.failure), id: null }
      const why = yield* decision(raised.success, r.task.id, r.asker.call_id)
      return { decision: why === null ? yield* allowed(raised.success) : deny(why), id: raised.success }
    })

    const denyMode = (task: Task, tool: string, input: unknown, rule: Rule | null) =>
      Effect.as(
        rule === null
          ? Effect.void
          : rules.record({ task, tool, input, rule: { tool: rule.tool, decision: "ask" }, result: { outcome: "denied", by: "mode" } }),
        { decision: deny(DONT_ASK_DENIAL), id: null },
      )

    const decide = Effect.fnUntraced(function* (asker: Asker, use: ToolUse) {
      const task = yield* tasks.get(asker.run.task_id)
      if (task === null) return { decision: deny(EXPIRED), id: null }
      const input = use.input ?? null
      const question = isQuestion(use.tool_name)
      const mode = yield* modeOf(task)
      const rule = yield* rules.decide(task, use.tool_name, mode)
      if (rule?.decision === "never") {
        yield* rules.record({ task, tool: use.tool_name, input, rule: { tool: rule.tool, decision: "never" }, result: { outcome: "blocked", by: "rule" } })
        return { decision: deny(blockedReason(rule.tool)), id: null }
      }
      if (rule?.decision === "allow") return { decision: allow(input), id: null }
      if (rule?.decision === "ask") {
        if (mode === "dontAsk") return yield* denyMode(task, use.tool_name, input, rule)
      } else {
        if (
          !question &&
          (use.preApproved === true || task.auto_allow.includes(use.tool_name) || (yield* writesOwnFolder(fs, dataDir, task, use.tool_name, input)))
        )
          return { decision: allow(input), id: null }
        const live = decisionIn(mode)
        if (live === true && !question) return { decision: allow(input), id: null }
        if (live === false) return { decision: deny(DONT_ASK_DENIAL), id: null }
      }
      return yield* askUser({
        asker,
        task,
        kind: "tool",
        tool: use.tool_name,
        input,
        toolUseId: use.tool_use_id,
        codex: use.codex,
        acp: use.acp,
        attention: reason(use.tool_name, input),
        rule: rule?.decision === "ask" ? rule : null,
        logged: use.tool_name,
      })
    })

    const ask = Effect.fn("Permissions.ask")(function* (asker: Asker, use: ToolUse) {
      return (yield* decide(asker, use)).decision
    })

    const askRule = Effect.fn("Permissions.askRule")(function* (asker: Asker, name: string, input: unknown, rule: Rule | null) {
      const task = yield* tasks.get(asker.run.task_id)
      if (task === null) return deny(EXPIRED)
      return (yield* modeOf(task)) === "dontAsk"
        ? (yield* denyMode(task, name, input, rule)).decision
        : (yield* askUser({ asker, task, kind: "tool", tool: name, input, toolUseId: null, attention: reason(name, input), rule, logged: name })).decision
    })

    const approve = Effect.fn("Permissions.approve")(function* (asker: Asker, kind: Exclude<PromptKind, "tool">, tool: string, input: unknown) {
      const task = yield* tasks.get(asker.run.task_id)
      if (task === null) return Result.fail(EXPIRED)
      const held = yield* rules.forTask(task)
      const found = held !== null && ASKS_ITSELF.includes(tool) ? boardRule(held, tool) : null
      const rule = found !== null && found.rule.decision === "ask" ? found.rule : null
      const asked = yield* askUser({
        asker,
        task,
        kind,
        tool,
        input,
        toolUseId: null,
        attention: approvalQuestion(kind, tool, input),
        rule,
        logged: `mcp__${BOARD_SERVER}__${tool}`,
      })
      if (asked.decision.behavior === "deny") return Result.fail(asked.decision.message)
      const row = asked.id === null ? Option.none() : yield* repo.get(asked.id)
      return Option.isSome(row) ? Result.succeed(parsed(row.value.input)) : Result.fail(EXPIRED)
    })

    const settlePending = Effect.fnUntraced(function* (
      row: PromptRow,
      status: "expired" | "skipped",
      note: string,
      outcome: "cancel" | "deny",
      by: AnsweredBy,
      shownNote: boolean,
    ) {
      const taken = yield* db.tx(
        Effect.gen(function* () {
          if (!(yield* repo.settle(row.id, "pending", { status, note, input: row.input }))) return false
          const now: PromptRow = { ...row, status, note: shownNote ? note : null }
          yield* rewrite(now, { outcome, message: note })
          yield* approvalChanged(now, false)
          return true
        }),
      )
      if (!taken) return false
      if (row.rule !== null) yield* rules.settle(row.id, status, by)
      yield* wake(row.id)
      return true
    })

    const expireFor = Effect.fn("Permissions.expireFor")(function* (scope: ExpireScope) {
      const rows = yield* repo.pendingIn(scope)
      for (const row of rows) yield* settlePending(row, "expired", EXPIRED, "cancel", "ended", false)
      if (scope._tag === "Call") for (const task of new Set(rows.map((r) => r.task_id))) yield* offer([yield* db.tx(backToWork(task, Actor.board))])
      if (scope._tag === "Task") yield* wakeTask(scope.task)
    })

    const sweep = Effect.fn("Permissions.sweep")(function* (at: Timestamp) {
      let denied = 0
      for (const row of yield* repo.due(at)) {
        if (!(yield* settlePending(row, "expired", EXPIRED_UNANSWERED, "cancel", "expiry", true))) continue
        denied += 1
        yield* offer([yield* db.tx(backToWork(row.task_id, Actor.board))])
      }
      return denied
    })

    const answer = Effect.fn("Permissions.answer")(function* (id: RequestId, a: PermissionAnswer, by: AnsweredBy) {
      const found = yield* repo.get(id)
      if (Option.isNone(found)) return yield* new PromptNotFound({ id })
      const row = found.value
      const question = isQuestion(row.tool_name)
      const plan = row.tool_name === EXIT_PLAN && row.kind === "tool"
      const allowIt = a.decision !== "deny"
      const always = a.decision === "allow_always" && row.kind === "tool" && !onlyTheUser(row.tool_name, row.rule)
      const late = row.status === "expired" && (question || plan)
      if (row.status !== "pending" && !late) return yield* new PromptNotPending({ id })
      if (late && (yield* readers.movedOn(row.task_id, WriteNo.make(row.write_no)))) return yield* new PromptMovedOn({ id })
      const picked = plan && allowIt && a.mode !== undefined && a.mode !== null ? a.mode : null
      if (picked === "plan") return yield* new Invalid({ field: "mode", reason: "mode must be one of the permission modes other than plan" })
      let input = parsed(row.input)
      let answers: ReadonlyArray<ReadonlyArray<string>> | null = null
      if (question && allowIt && a.answers !== undefined && a.answers !== null) {
        const checked = checkAnswers(input, a.answers)
        if (Result.isFailure(checked)) return yield* new Invalid({ field: "answers", reason: checked.failure })
        answers = checked.success
        input = { ...(Predicate.isObject(input) && !Array.isArray(input) ? input : {}), answers: toolAnswers(row.tool_name, input, answers) }
      }
      let edited = false
      const given = a.input ?? null
      const codex = given !== null && (yield* store.request(row.task_id, row.id))?.request.metadata?.["codex"] !== undefined
      if (given !== null && (!allowIt || row.kind !== "tool" || question || plan || codex)) return yield* new Invalid({ field: "input", reason: EDIT_REFUSED })
      const editedTo = given !== null && (yield* toJson(given)) !== (yield* toJson(input ?? null)) ? given : null
      if (editedTo !== null) input = editedTo
      if (allowIt && row.kind === "automation" && a.automation !== undefined && a.automation !== null) {
        const made = withModelEffort(input, a.automation)
        if (Result.isFailure(made)) return yield* new Invalid({ field: "automation", reason: made.failure })
        if (made.success !== null) {
          input = made.success
          edited = true
        }
      }
      const feedback = plan && !allowIt ? a.feedback?.trim() || null : null
      const note = a.message !== undefined && a.message !== null ? a.message : feedback !== null || (plan && !allowIt) ? keepPlanningNote(feedback) : null
      const status: PromptStatus = allowIt ? "allowed" : "denied"
      const settled: PromptRow = { ...row, status, note, input: yield* toJson(input) }
      const cause = by === "user" ? Actor.user : Actor.board
      const extra: ThreadMetadata = {
        ...(answers === null ? {} : { answers: shownAnswers(input, answers) }),
        ...(feedback === null ? {} : { feedback }),
        ...(picked === null ? {} : { mode: picked }),
        ...(late ? { late: true } : {}),
        ...(editedTo === null ? {} : { edited: true }),
      }
      const shown = Effect.gen(function* () {
        const stored = yield* store.request(row.task_id, row.id)
        const qs = stored?.request.type === "question" ? stored.request.questions : []
        const resolution: ThreadRequest["resolution"] =
          answers !== null
            ? { outcome: "answer", answers: Object.fromEntries(answers.map((list, i) => [qs[i]?.id ?? String(i), [...list]])) }
            : allowIt
              ? { outcome: "allow", ...(always ? { always: true } : {}) }
              : { outcome: "deny", ...(note === null ? {} : { message: note }) }
        yield* rewrite(settled, resolution, edited ? { ...extra, input } : extra)
        yield* approvalChanged(settled, false)
      })
      const done = yield* db.tx(
        Effect.gen(function* () {
          if (!(yield* repo.settle(id, row.status, { status, note, input: settled.input }))) return yield* new PromptNotPending({ id })
          const task = yield* tasks.get(row.task_id)
          const mode = task !== null && allowIt && plan ? modeAfterPlan(task.permission_mode, yield* inherited(task), picked) : undefined
          const made: Array<Change | null> = []
          if (mode !== undefined) made.push(yield* writeTask(row.task_id, () => ({ permission_mode: mode }), cause))
          if (always)
            made.push(
              yield* writeTask(row.task_id, (t) => (t.auto_allow.includes(row.tool_name) ? null : { auto_allow: [...t.auto_allow, row.tool_name] }), cause),
            )
          if (!late) {
            yield* shown
            made.push(yield* backToWork(row.task_id, cause))
          }
          return { made, modeChanged: mode !== undefined, before: task }
        }),
      )
      yield* offer(done.made)
      if (row.rule !== null) yield* rules.settle(id, status, by, editedTo === null ? undefined : { input: editedTo })
      yield* wake(id)
      if (done.modeChanged) yield* applyMode(row.task_id)
      if (!late) return status
      const text = question
        ? allowIt && answers !== null
          ? lateAnswers(parsed(row.input), answers)
          : null
        : allowIt
          ? planApprovedLate
          : keepPlanningLate(feedback)
      if (text !== null) {
        const sent = yield* Effect.result(runs.send(row.task_id, { text, source: "user" }))
        if (Result.isFailure(sent)) {
          yield* db.tx(
            Effect.gen(function* () {
              yield* repo.settle(id, status, { status: "expired", note: null, input: row.input })
              if (done.modeChanged && done.before !== null) {
                const was = done.before.permission_mode
                yield* offer([yield* writeTask(row.task_id, () => ({ permission_mode: was }), cause)])
              }
            }),
          )
          return yield* sent.failure
        }
      }
      yield* db.tx(shown)
      return status
    })

    const skipFor = Effect.fn("Permissions.skipFor")(function* (task: TaskId) {
      let skipped = 0
      for (const row of (yield* repo.pending({ task })).filter((r) => skippedByMessage(r.kind, r.tool_name))) {
        if (yield* settlePending(row, "skipped", SKIPPED, "deny", "message", true)) skipped += 1
      }
      if (skipped > 0) yield* offer([yield* db.tx(backToWork(task, Actor.user))])
      return skipped
    })

    const applyMode: (taskId: TaskId) => Effect.Effect<void> = Effect.fn("Permissions.applyMode")(function* (taskId: TaskId) {
      const task = yield* tasks.get(taskId)
      const allowIt = task === null ? null : decisionIn(yield* modeOf(task))
      if (allowIt === null) return
      for (const row of (yield* repo.pending({ task: taskId })).filter((r) => r.kind === "tool" && !(allowIt && onlyTheUser(r.tool_name, r.rule)))) {
        yield* answer(row.id, allowIt ? { decision: "allow" } : { decision: "deny", message: DONT_ASK_DENIAL }, "mode").pipe(Effect.ignore)
      }
    })

    const answerControl = (run: Run, requestId: string, use: ToolUse) => {
      const call = promptCallId(run.id, requestId)
      return Effect.gen(function* () {
        if (!(yield* SubscriptionRef.modify(inflight, (all) => (all.has(call) ? [false, all] : ([true, new Set([...all, call])] as const))))) return
        yield* Effect.gen(function* () {
          const before = yield* repo.byCall(call, use.tool_name)
          if (Option.isSome(before) && before.value.answered) return
          const asked = yield* decide({ run, call_id: call, control_id: requestId }, use)
          if ((yield* Ref.get(cancelled)).has(call)) return
          const sent =
            use.codex === undefined
              ? yield* requests.respond(run.id, { subtype: "success", request_id: requestId, response: asked.decision })
              : yield* requests.respondCodex(run.id, use.codex.id, { result: promptAnswer(use.codex, asked.decision) })
          if (sent && asked.id !== null) yield* repo.markAnswered(asked.id)
        }).pipe(
          Effect.ensuring(
            Effect.all([SubscriptionRef.update(inflight, (all) => withoutOne(all, call)), Ref.update(cancelled, (all) => withoutOne(all, call))], {
              concurrency: 1,
              discard: true,
            }),
          ),
        )
      }).pipe(Effect.annotateLogs({ module: "permissions" }))
    }

    const onControl = Effect.fn("Permissions.onControl")(function* (run: Run, line: ControlRequest) {
      if (line.request.subtype === "can_use_tool" && "tool_name" in line.request)
        yield* answerControl(run, line.request_id, {
          tool_name: line.request.tool_name,
          input: line.request.input ?? null,
          tool_use_id: line.request.tool_use_id ?? null,
        })
    })

    const onCodex = Effect.fn("Permissions.onCodex")(function* (run: Run, request: CodexRequest, prompt: CodexPrompt) {
      const acp = yield* dirs.isAcp(run.id)
      const spec = acp ? yield* dirs.acpSpec(run.id) : null
      const preApproved =
        spec !== null &&
        request.method === "acp/requestPermission" &&
        field(request.params, "server_named") === true &&
        isApprovedMcp(spec.approved_mcp, strField(request.params, "server"), strField(request.params, "server_tool"))
      yield* answerControl(run, yield* codexRequestId(prompt.ask.id), {
        tool_name: prompt.tool_name,
        input: prompt.input,
        tool_use_id: prompt.tool_use_id,
        codex: prompt.ask,
        acp,
        ...(preApproved ? { preApproved: true } : {}),
      })
    })

    const onCancel = Effect.fn("Permissions.onCancel")(function* (run: Run, requestId: string) {
      const call = promptCallId(run.id, requestId)
      if (!(yield* SubscriptionRef.get(inflight)).has(call)) return
      yield* Ref.update(cancelled, (all) => new Set([...all, call]))
      yield* expireFor({ _tag: "Call", call })
    })

    const expireOrphans = Effect.gen(function* () {
      for (const row of yield* repo.orphans) yield* settlePending(row, "expired", EXPIRED, "cancel", "ended", false)
    }).pipe(Effect.withSpan("Permissions.expireOrphans"), Effect.annotateLogs({ module: "permissions" }))

    const resume = Effect.fn("Permissions.resume")(function* (run: Run) {
      for (const row of yield* repo.unanswered(run.id)) {
        if (row.control_id === null) continue
        yield* Effect.logInfo(`run=${run.id} waiting again on permission prompt ${row.control_id}`)
        const stored = yield* store.request(row.task_id, row.id)
        const toolUse = stored?.request.metadata?.["tool_use_id"]
        const codex = Option.getOrUndefined(decodeCodexAsk(stored?.request.metadata?.["codex"]))
        yield* FiberSet.run(
          background,
          answerControl(run, row.control_id, {
            tool_name: row.tool_name,
            input: parsed(row.input),
            tool_use_id: typeof toolUse === "string" ? toolUse : null,
            ...(codex === undefined ? {} : { codex }),
          }),
        )
      }
    })

    return {
      ask,
      askRule,
      approve,
      asked: (call: string) =>
        Effect.map(
          repo.asked(call),
          Option.map((row) => parsed(row.input)),
        ),
      answer,
      skipFor,
      pending: Effect.fn("Permissions.pending")(function* (filter: { readonly task?: TaskId | undefined; readonly profile?: ProfileId | undefined }) {
        return (yield* repo.pending(filter)).map((r): PendingPermission => ({
          id: r.id,
          task_id: r.task_id,
          tool_name: r.tool_name,
          input: parsed(r.input),
          created_at: r.created_at,
          expires_at: r.expires_at,
          rule: r.rule,
        }))
      }),
      approvals: Effect.map(repo.approvals, (rows) => rows.flatMap((r) => Option.toArray(approvalOf(r)))),
      applyMode,
      expireFor,
      sweep,
      expireOrphans,
      resume,
      ended: Effect.fn("Permissions.ended")(function* (run: Run, idle: boolean) {
        yield* expireFor(idle ? { _tag: "Task", task: run.task_id } : { _tag: "Run", run: run.id })
      }),
      onControl,
      onCancel,
      onCodex,
      settled: (call: string) =>
        SubscriptionRef.changes(inflight).pipe(
          Stream.filter((all) => !all.has(call)),
          Stream.runHead,
          Effect.asVoid,
        ),
      asking: (call: string) =>
        SubscriptionRef.changes(waiters).pipe(
          Stream.map((all) => [...all].find(([, w]) => w.call === call)?.[0]),
          Stream.filter((id): id is RequestId => id !== undefined),
          Stream.runHead,
          Effect.flatMap((found) => (Option.isSome(found) ? Effect.succeed(found.value) : Effect.never)),
        ),
      notAsking: (call: string) =>
        SubscriptionRef.changes(waiters).pipe(
          Stream.filter((all) => ![...all.values()].some((w) => w.call === call)),
          Stream.runHead,
          Effect.asVoid,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(Permissions, Permissions.make)

  static readonly sweeper = Layer.effectDiscard(
    Effect.gen(function* () {
      const permissions = yield* Permissions
      yield* nowTimestamp.pipe(
        Effect.flatMap(permissions.sweep),
        Effect.catchCause((cause) => Effect.logWarning("expiring prompts failed", cause)),
        Effect.repeat(Schedule.spaced(SWEEP_EVERY)),
        Effect.annotateLogs({ module: "permissions" }),
        Effect.forkScoped,
      )
    }),
  )

  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      const permissions = yield* Permissions
      const requests = yield* AgentRequests
      yield* requests.register("can_use_tool", {
        handle: permissions.onControl,
        cancel: permissions.onCancel,
        resume: permissions.resume,
        ended: permissions.ended,
      })
      yield* requests.registerCodex("prompt", { handle: permissions.onCodex })
    }),
  )
}
