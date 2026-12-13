import { Schema } from "effect"
import { AutomationId, ProfileId, ProjectId, TaskId } from "./ids.ts"
import { NullNum, NullStr, OptKeyBool, OptKeyNullStr, OptKeyStr, StrArr } from "./schema.ts"
import { DocumentLabel, Status } from "./task.ts"
import { Timestamp } from "./time.ts"

export const Weekday = Schema.Literals(["mon", "tue", "wed", "thu", "fri", "sat", "sun"])
export type Weekday = typeof Weekday.Type

export const FilterOp = Schema.Literals(["equals", "not_equals", "starts_with", "contains", "in", "not_in", "exists", "not_exists"])
export type FilterOp = typeof FilterOp.Type

export const Filter = Schema.Struct({ path: Schema.String, op: FilterOp, value: Schema.Unknown })
export type Filter = typeof Filter.Type

export const Trigger = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("interval"), every_minutes: Schema.Int }),
  Schema.Struct({ kind: Schema.Literal("daily"), time: Schema.String, weekdays: Schema.Array(Weekday) }),
  Schema.Struct({ kind: Schema.Literal("cron"), expr: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("at"), at: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("webhook"), filters: Schema.Array(Filter), coalesce_seconds: Schema.Int, coalesce_key: Schema.String }),
])
export type Trigger = typeof Trigger.Type

export const AssistantMode = Schema.Literals(["fresh", "thread"])
export type AssistantMode = typeof AssistantMode.Type

export const Action = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("create_task"),
    title: Schema.String,
    description: Schema.String,
    task_type: Schema.NullOr(Schema.Literal("scratch")),
    labels: Schema.optionalKey(Schema.Array(DocumentLabel)),
    claude_config_id: NullStr,
    model: NullStr,
    effort: NullStr,
    status: Schema.Literals(["todo", "backlog"]),
    start: Schema.Boolean,
  }),
  Schema.Struct({ kind: Schema.Literal("send_to_task"), task_id: Schema.String, message: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("message_assistant"), message: Schema.String, mode: AssistantMode }),
])
export type Action = typeof Action.Type

export const ActiveHours = Schema.Struct({ start: Schema.String, end: Schema.String, weekdays: Schema.Array(Weekday) })
export type ActiveHours = typeof ActiveHours.Type

const FilterInput = Schema.Struct({ path: Schema.String, op: FilterOp, value: Schema.optionalKey(Schema.Unknown) })

export const TriggerInput = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("interval"), every_minutes: Schema.Int }),
  Schema.Struct({ kind: Schema.Literal("daily"), time: Schema.String, weekdays: Schema.optionalKey(StrArr) }),
  Schema.Struct({ kind: Schema.Literal("cron"), expr: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("at"), at: Schema.String }),
  Schema.Struct({
    kind: Schema.Literal("webhook"),
    filters: Schema.optionalKey(Schema.Array(FilterInput)),
    coalesce_seconds: Schema.optionalKey(Schema.Int),
    coalesce_key: OptKeyStr,
  }),
])
export type TriggerInput = typeof TriggerInput.Type

export const ActionInput = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("create_task"),
    title: Schema.String,
    description: OptKeyStr,
    task_type: OptKeyNullStr,
    labels: Schema.optionalKey(StrArr),
    claude_config_id: OptKeyNullStr,
    model: OptKeyNullStr,
    effort: OptKeyNullStr,
    status: OptKeyStr,
    start: OptKeyBool,
  }),
  Schema.Struct({ kind: Schema.Literal("send_to_task"), task_id: Schema.String, message: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("message_assistant"), message: Schema.String, mode: Schema.optionalKey(AssistantMode) }),
])
export type ActionInput = typeof ActionInput.Type

export const ActiveHoursInput = Schema.Struct({ start: Schema.String, end: Schema.String, weekdays: Schema.optionalKey(StrArr) })
export type ActiveHoursInput = typeof ActiveHoursInput.Type

export const NewAutomation = Schema.Struct({
  name: Schema.String,
  trigger: TriggerInput,
  action: ActionInput,
  enabled: OptKeyBool,
  secret: OptKeyNullStr,
  active_hours: Schema.optionalKey(Schema.NullOr(ActiveHoursInput)),
  precheck: OptKeyNullStr,
  budget_usd: Schema.optionalKey(NullNum),
})
export interface NewAutomation extends Schema.Schema.Type<typeof NewAutomation> {}

export const AutomationPatch = Schema.Struct({
  name: OptKeyStr,
  enabled: OptKeyBool,
  trigger: Schema.optionalKey(TriggerInput),
  action: Schema.optionalKey(ActionInput),
  secret: OptKeyNullStr,
  rotate_token: OptKeyBool,
  active_hours: Schema.optionalKey(Schema.NullOr(ActiveHoursInput)),
  precheck: OptKeyNullStr,
  budget_usd: Schema.optionalKey(NullNum),
})
export interface AutomationPatch extends Schema.Schema.Type<typeof AutomationPatch> {}

export const RunSource = Schema.Literals(["schedule", "webhook", "manual"])
export type RunSource = typeof RunSource.Type

export const AutomationRunStatus = Schema.Literals(["pending", "coalesced", "running", "ok", "failed", "skipped", "filtered", "duplicate", "rejected"])
export type AutomationRunStatus = typeof AutomationRunStatus.Type

export const RunOutcome = Schema.Literals(["quiet", "reported", "asked", "failed", "stopped"])
export type RunOutcome = typeof RunOutcome.Type

export const AutomationRun = Schema.Struct({
  id: Schema.String,
  automation_id: AutomationId,
  source: RunSource,
  status: AutomationRunStatus,
  detail: NullStr,
  outcome: Schema.NullOr(RunOutcome),
  cost_usd: NullNum,
  task_id: Schema.NullOr(TaskId),
  delivery_id: NullStr,
  event: NullStr,
  count: Schema.Int,
  batch_id: NullStr,
  due_at: NullStr,
  created_at: Timestamp,
  finished_at: NullStr,
  task: Schema.optionalKey(Schema.Struct({ key: Schema.String, title: Schema.String, status: Status, running: Schema.Boolean })),
})
export interface AutomationRun extends Schema.Schema.Type<typeof AutomationRun> {}

export const Automation = Schema.Struct({
  id: AutomationId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  enabled: Schema.Boolean,
  trigger: Trigger,
  action: Action,
  active_hours: Schema.NullOr(ActiveHours),
  precheck: NullStr,
  budget_usd: NullNum,
  next_run_at: NullStr,
  last_run_at: NullStr,
  created_at: Timestamp,
  updated_at: Timestamp,
  cost_usd: Schema.Finite,
  cost_today_usd: Schema.Finite,
  hook_path: OptKeyStr,
  has_secret: OptKeyBool,
  last_run: Schema.NullOr(AutomationRun),
})
export interface Automation extends Schema.Schema.Type<typeof Automation> {}

export const HostTimeZone = Schema.Struct({ name: NullStr, offset: Schema.String })
export interface HostTimeZone extends Schema.Schema.Type<typeof HostTimeZone> {}

export const AutomationList = Schema.Struct({ automations: Schema.Array(Automation), time_zone: HostTimeZone })
export interface AutomationList extends Schema.Schema.Type<typeof AutomationList> {}

export const AutomationRuns = Schema.Struct({
  runs: Schema.Array(AutomationRun),
  latest_delivery: Schema.NullOr(Schema.Struct({ body: Schema.Unknown, event: NullStr })),
})
export interface AutomationRuns extends Schema.Schema.Type<typeof AutomationRuns> {}
