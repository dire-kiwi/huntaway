import { Context, Effect, Layer, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import type {
  ActionOutcome,
  AnsweredBy,
  ApprovalAction,
  ApprovalRulesUpdate,
  ApprovalRulesView,
  PermissionMode,
  ProfileId,
  RequestId,
  Task,
  TaskId,
} from "@huntaway/contracts"
import { decide, forMode, isBoardTool } from "@huntaway/shared"
import type { Rule, Rules } from "@huntaway/shared"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { elapsedMs, Telemetry } from "../platform/Telemetry.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ApprovalRulesRepo } from "./ApprovalRulesRepo.ts"
import { BOARD_SERVER, boardRule, checkRules, CREATE_TASK_TOOLS, defaultRuleSet, GOOGLE_SERVER, summarize } from "./rules.ts"

export const MAX_LISTED = 500
export const DEFAULT_LISTED = 200

export type RuledTask = Pick<Task, "id" | "profile_id" | "kind" | "task_type" | "parent_id">

export interface ActionEntry {
  readonly task: { readonly id: TaskId; readonly profile_id: ProfileId }
  readonly tool: string
  readonly input: unknown
  readonly rule: Rule & { readonly decision: "ask" | "never" }
  readonly result: { readonly request: RequestId } | { readonly outcome: Exclude<ActionOutcome, "pending">; readonly by: AnsweredBy }
}

const isAssistant = (task: Pick<Task, "kind" | "task_type">) => task.kind === "task" && task.task_type === "assistant"

const view = (saved: Rules | null): ApprovalRulesView => {
  const defaults = defaultRuleSet()
  const rules = saved ?? defaults
  return {
    rules: rules.rules,
    expiry_minutes: rules.expiry_minutes,
    is_default: saved === null,
    defaults,
    board_server: BOARD_SERVER,
    google_server: GOOGLE_SERVER,
    create_task_tools: CREATE_TASK_TOOLS,
  }
}

export class ApprovalRules extends Context.Service<ApprovalRules>()("huntaway-server/agents/ApprovalRules", {
  make: Effect.gen(function* () {
    const repo = yield* ApprovalRulesRepo
    const profiles = yield* ProfileRepo
    const tasks = yield* TaskRepo
    const db = yield* Db
    const telemetry = yield* Telemetry
    const events = yield* Events
    const random = yield* SecureRandom.SecureRandom

    const profileExists = (id: ProfileId) =>
      Effect.flatMap(profiles.get(id), (found) => (Option.isSome(found) ? Effect.void : Effect.fail(new ProfileNotFound({ id }))))
    const rules = (profile: ProfileId) => Effect.map(repo.saved(profile), (saved) => saved ?? defaultRuleSet())

    const forTask = Effect.fn("ApprovalRules.forTask")(function* (task: RuledTask) {
      if (!isAssistant(task)) {
        if (task.parent_id === null) return null
        const parent = yield* tasks.get(task.parent_id)
        if (parent === null || !isAssistant(parent)) return null
      }
      return yield* rules(task.profile_id)
    })

    const emitAction = (action: ApprovalAction, profile: ProfileId) =>
      events.emit({ type: "approval_log", profile_id: profile, task_id: action.task_id, action })

    const record = Effect.fn("ApprovalRules.record")(function* (entry: ActionEntry) {
      const id = yield* random.uuidV4().pipe(Effect.orDie)
      const now = yield* nowTimestamp
      const pending = "request" in entry.result
      const action: ApprovalAction = {
        id,
        task_id: entry.task.id,
        request_id: "request" in entry.result ? entry.result.request : null,
        tool_name: entry.tool,
        summary: yield* summarize(entry.input),
        rule: entry.rule.tool,
        decision: entry.rule.decision,
        outcome: "outcome" in entry.result ? entry.result.outcome : "pending",
        answered_by: "by" in entry.result ? entry.result.by : null,
        created_at: now,
        decided_at: pending ? null : now,
      }
      yield* db.tx(Effect.andThen(repo.insert(entry.task.profile_id, action), emitAction(action, entry.task.profile_id)))
      if (!pending) {
        const { tool_name: tool, decision: status, outcome, rule, answered_by } = action
        yield* telemetry.taskEvent(entry.task.id, { ts: now, event: "permission", tool, status, outcome, attrs: { rule, by: answered_by ?? "" } })
      }
      return action
    })

    return {
      get: Effect.fn("ApprovalRules.get")(function* (profile: ProfileId) {
        return yield* db.tx(Effect.andThen(profileExists(profile), Effect.map(repo.saved(profile), view)))
      }),
      set: Effect.fn("ApprovalRules.set")(function* (profile: ProfileId, update: ApprovalRulesUpdate) {
        return yield* db.tx(
          Effect.gen(function* () {
            yield* profileExists(profile)
            if (update.reset === true) yield* repo.save(profile, null)
            else {
              const current = yield* rules(profile)
              yield* repo.save(
                profile,
                yield* checkRules({ rules: update.rules ?? current.rules, expiry_minutes: update.expiry_minutes ?? current.expiry_minutes }),
              )
            }
            const saved = view(yield* repo.saved(profile))
            yield* events.emit({ type: "approval_rules", profile_id: profile, rules: saved })
            return saved
          }),
        )
      }),
      rules,
      forTask,
      decide: Effect.fn("ApprovalRules.decide")(function* (task: RuledTask, tool: string, mode: PermissionMode) {
        const held = yield* forTask(task)
        return held === null ? null : decide(forMode(held, mode), tool)
      }),
      decideBoardTool: Effect.fn("ApprovalRules.decideBoardTool")(function* (task: RuledTask, tool: string) {
        const held = yield* forTask(task)
        return held === null ? null : boardRule(held, tool)
      }),
      record,
      blocked: Effect.fn("ApprovalRules.blocked")(function* (task: RuledTask, tool: string, input: unknown) {
        const held = yield* forTask(task)
        if (held === null || isBoardTool(tool)) return
        const rule = decide(held, tool)
        if (rule !== null && rule.decision === "never")
          yield* record({ task, tool, input, rule: { tool: rule.tool, decision: "never" }, result: { outcome: "blocked", by: "rule" } })
      }),
      settle: Effect.fn("ApprovalRules.settle")(function* (
        request: RequestId,
        outcome: "allowed" | "denied" | "expired" | "skipped",
        by: AnsweredBy,
        edited?: { readonly input: unknown },
      ) {
        const now = yield* nowTimestamp
        const summary = edited === undefined ? null : yield* summarize(edited.input)
        const action = yield* db.tx(
          Effect.gen(function* () {
            const row = yield* repo.settle(request, outcome, by, now, summary)
            if (row === null) return null
            const { profile_id, ...rest } = row
            yield* emitAction(rest, profile_id)
            return rest
          }),
        )
        if (action !== null)
          yield* telemetry.taskEvent(action.task_id, {
            event: "permission",
            tool: action.tool_name,
            status: action.decision,
            outcome,
            wait_ms: elapsedMs(action.created_at, now),
            attrs: { rule: action.rule, by },
          })
      }),
      log: Effect.fn("ApprovalRules.log")(function* (filter: { readonly profile_id: ProfileId; readonly limit?: number | undefined }) {
        yield* profileExists(filter.profile_id)
        return yield* repo.list(filter.profile_id, Math.min(Math.max(Math.trunc(filter.limit ?? DEFAULT_LISTED), 1), MAX_LISTED))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
