import { Context, Effect, Layer, Schema } from "effect"
import { ApprovalAction, ApprovalRule, ProfileId } from "@huntaway/contracts"
import type { ActionOutcome, AnsweredBy, RequestId, Timestamp } from "@huntaway/contracts"
import type { Rules } from "@huntaway/shared"
import { NullableJsonColumn, rowsOf, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { DEFAULT_EXPIRY_MINUTES } from "./rules.ts"

export const KEEP = 5000

const StoredRules = Schema.Struct({ rules: Schema.Array(ApprovalRule), expiry_minutes: Schema.optional(Schema.Int) })
const ruleRows = rowsOf(Schema.Struct({ approval_rules: NullableJsonColumn(StoredRules) }))

export const ActionRow = Schema.Struct({ ...ApprovalAction.fields, profile_id: ProfileId })
export interface ActionRow extends Schema.Schema.Type<typeof ActionRow> {}

const ACTION_COLUMNS = Object.keys(ApprovalAction.fields).join(", ")
const actionRowRows = rowsOf(ActionRow)
const actionRows = rowsOf(ApprovalAction)

export class ApprovalRulesRepo extends Context.Service<ApprovalRulesRepo>()("huntaway-server/agents/ApprovalRulesRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      saved: (profile: ProfileId) =>
        Effect.map(ruleRows(sql`SELECT approval_rules FROM profiles WHERE id = ${profile}`), (rows): Rules | null => {
          const stored = rows[0]?.approval_rules ?? null
          if (stored === null) return null
          const expiry = stored.expiry_minutes ?? DEFAULT_EXPIRY_MINUTES
          return expiry < 0 ? null : { rules: stored.rules, expiry_minutes: expiry }
        }),
      save: (profile: ProfileId, rules: Rules | null) =>
        Effect.gen(function* () {
          const value = rules === null ? null : yield* toJson({ rules: rules.rules, expiry_minutes: rules.expiry_minutes })
          yield* sql`UPDATE profiles SET approval_rules = ${value} WHERE id = ${profile}`
        }).pipe(Effect.orDie),
      insert: (profile: ProfileId, a: ApprovalAction) =>
        Effect.gen(function* () {
          yield* sql`INSERT INTO approval_log ${sql.insert({
            id: a.id,
            profile_id: profile,
            task_id: a.task_id,
            request_id: a.request_id,
            tool_name: a.tool_name,
            summary: a.summary,
            rule: a.rule,
            decision: a.decision,
            outcome: a.outcome,
            answered_by: a.answered_by,
            created_at: a.created_at,
            decided_at: a.decided_at,
          })}`
          yield* sql`DELETE FROM approval_log WHERE profile_id = ${profile} AND id NOT IN
            (SELECT id FROM approval_log WHERE profile_id = ${profile} ORDER BY created_at DESC, rowid DESC LIMIT ${KEEP})`
        }).pipe(Effect.orDie),
      settle: (request: RequestId, outcome: ActionOutcome, by: AnsweredBy, at: Timestamp, summary: string | null) =>
        Effect.gen(function* () {
          const changed = yield* sql<{ readonly id: string }>`UPDATE approval_log SET outcome = ${outcome}, answered_by = ${by}, decided_at = ${at},
            summary = COALESCE(${summary}, summary) WHERE request_id = ${request} AND outcome = 'pending' RETURNING id`
          if (changed.length === 0) return null
          return (yield* actionRowRows(sql.unsafe(`SELECT ${ACTION_COLUMNS}, profile_id FROM approval_log WHERE request_id = ?`, [request])))[0] ?? null
        }).pipe(Effect.orDie),
      list: (profile: ProfileId, limit: number) =>
        actionRows(
          sql.unsafe(`SELECT ${ACTION_COLUMNS} FROM approval_log WHERE profile_id = ? ORDER BY created_at DESC, rowid DESC LIMIT ?`, [profile, limit]),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
