import { Effect, Option, Schema } from "effect"
import { DocumentLabel, Effort, FilterOp, Weekday } from "@huntaway/contracts"
import type { ActionInput, TriggerInput } from "@huntaway/contracts"
import { AutomationApprovals } from "../../automations/AutomationApprovals.ts"
import type { CreationRequest, GuardsGiven } from "../../automations/AutomationApprovals.ts"
import { AutomationRepo } from "../../automations/AutomationRepo.ts"
import type { StoredAutomation } from "../../automations/AutomationRepo.ts"
import { Automations } from "../../automations/Automations.ts"
import { MIN_INTERVAL_MINUTES } from "../../automations/model.ts"
import { ProfileRepo } from "../../profiles/ProfileRepo.ts"
import { isAssistants } from "../../tasks/checks.ts"
import { makeReach } from "../resolve.ts"
import { AssistantOnly, ToolError } from "../tool.ts"
import type { LocalCaller } from "../tool.ts"
import { ann, boardDef, opt, optAnn, optBool, optInt, optNullStr, optStr, PLAN_READ, str } from "../toolHelpers.ts"
import { given, optProfile, optProject, threadTool, told } from "./common.ts"
import type { ServiceError } from "./common.ts"

const AutomationRef = str("The automation's id, or its name in project_id (or with routines=true, among your profile's routines; see list_automations)")
const routines = optBool(
  "Your own profile's routines (automations that wake its assistant) rather than a project's automations. The default for the assistant, and for an action of kind message_assistant",
)
const scopeFields = { project_id: optProject, profile: optProfile, routines }
const reason = optStr("Why, shown to the user when they're asked to approve it")

const TriggerArg = ann(
  Schema.Struct({
    kind: Schema.Literals(["interval", "daily", "cron", "at", "webhook"]),
    expr: optStr("For cron: the expression"),
    at: optStr("For at: when it runs"),
    every_minutes: optInt(`At least ${MIN_INTERVAL_MINUTES}`),
    time: optStr("A time of day like 09:30, or several separated by commas like 11:00, 16:30"),
    weekdays: opt(Schema.Array(Weekday)),
    filters: optAnn(
      Schema.Array(Schema.Struct({ path: Schema.String, op: FilterOp, value: opt(Schema.Unknown) })),
      "Conditions a delivery must meet: path names a value as templates do (event, action, labels, body.issue.user.login…)",
    ),
    coalesce_seconds: optInt("Deliveries within this many seconds of the first make one run, with the latest one's values (0: each runs by itself)"),
    coalesce_key: optStr("With coalescing, only deliveries with the same key (a template such as {{body.issue.number}}) go together"),
  }),
  `What starts it: {kind: 'interval', every_minutes} (${MIN_INTERVAL_MINUTES} minutes to 31 days, counted from when it's turned on or changed); ` +
    "{kind: 'daily', time: 'HH:MM', weekdays} (in the host's time zone, on those weekdays, or every day with none; several times as 'HH:MM, HH:MM'); " +
    "{kind: 'cron', expr} (5 fields: minute hour day-of-month month day-of-week, in the host's time zone, e.g. '0 8 * * mon-fri'); " +
    "{kind: 'at', at} (once, at a time like '2026-11-05 09:30' in the host's time zone or RFC 3339; then it turns itself off); " +
    "or {kind: 'webhook', filters, coalesce_seconds, coalesce_key}: each POST to its URL that passes all the filters. Use the fields of its kind.",
)

const ActionArg = ann(
  Schema.Struct({
    kind: Schema.Literals(["create_task", "send_to_task", "message_assistant"]),
    mode: optAnn(Schema.Literals(["fresh", "thread"]), "For message_assistant: a fresh thread (default) or the assistant's own"),
    title: optStr(),
    description: optStr("Instructions for the new task's agent (markdown)"),
    task_type: optAnn(Schema.Literals(["scratch"]), "Leave out for a code task"),
    labels: optAnn(Schema.Array(DocumentLabel), "Documents the task's agent writes besides its other work: a plan, an artifact (an HTML page) or a diagram"),
    claude_config_id: optStr("One of the project's agent configs; leave out for its default"),
    model: optStr(),
    effort: opt(Effort),
    status: optAnn(Schema.Literals(["todo", "backlog"]), "Where the task goes (default todo); a started task moves to in_progress"),
    start: optBool("Start the new task's agent straight away"),
    task_id: optStr("The task to message: an id or key of a task in the same project"),
    message: optStr(),
  }),
  "What it does: {kind: 'create_task', title, description, task_type, labels, claude_config_id, model, effort, status, start} creates a task in the automation's project, " +
    "or {kind: 'send_to_task', task_id, message} sends a message to one of the project's tasks. A routine's (a profile's) is {kind: 'message_assistant', message, mode}: " +
    "mode 'fresh' (the default) runs it in a new thread under the assistant, whose last message is posted to the assistant as a report unless it's NO_REPLY; " +
    "'thread' sends it to the assistant's own thread. Title, description and message are templates: " +
    "{{body.<path>}}, {{headers.<name>}}, {{query.<name>}}, {{event}}, {{action}}, {{labels}} and {{delivery}} from a webhook delivery, and {{precheck}} (what the precheck printed) " +
    "(marked as untrusted data for the agent), and {{date}}, {{time}}, {{now}}, {{automation}}, {{count}}, {{last_run}} (when its last run that went ahead started, or never) and {{quiet_runs}} (how many of its latest runs in a row were quiet) from the board.",
)

const guardFields = {
  active_hours: optAnn(
    Schema.NullOr(Schema.Struct({ start: str("e.g. 08:00"), end: str("e.g. 22:00"), weekdays: opt(Schema.Array(Weekday)) })),
    "The hours its scheduled runs may start in (host time zone; end may be past midnight), on weekdays (none for every day): a scheduled run waits for them, a delivery outside them is skipped. Not for at, nor Run now. null for any time",
  ),
  precheck: optNullStr(
    "A bash command run before each run, in the assistant's workspace (or the project's folder): exit 0 runs it, with what it printed as {{precheck}}; exit 1 skips the run (nothing new); anything else fails it. A routine's has HUNTAWAY_MINUTES_SINCE_USER_MESSAGE, the whole minutes since the user last messaged the assistant (unset if never). null or blank for none",
  ),
  budget_usd: optAnn(
    Schema.NullOr(Schema.Finite),
    "What its runs may cost a day (host time zone): once they have, it's skipped until tomorrow. A run's cost is its agent's: a routine's thread (or the assistant's run that took its message), or for a project's automation the first run of the task it made and started, or the run that took its message in. null or 0 for no limit",
  ),
}

const ASKS = "It asks the user to approve it first (say why in reason): the call waits for their answer, and if they don't approve it nothing changes."
const GUARD_NULLS = ["active_hours", "precheck", "budget_usd"]

export const ListAutomations = boardDef(
  "list_automations",
  "List a project's automations, or with routines=true your profile's routines: what starts each one (an interval, a time of day, a cron expression, a time or a webhook), what it does (create a task or message one, or wake the assistant), whether it's on, when it next runs, its latest run and what its runs cost. The time zone the times are in comes with them.",
  scopeFields,
  PLAN_READ,
).annotate(AssistantOnly, true)

export const CreateAutomation = boardDef(
  "create_automation",
  "Add an automation to a project: it creates a task there, or sends a message to one of its tasks, on a schedule or whenever its webhook URL gets a delivery " +
    `(e.g. from GitHub). Or a routine to your profile (an action of kind message_assistant): it wakes the assistant. Only when the user asks for one. ${ASKS} ` +
    "For a webhook, the result has its hook_path (and webhook_url, if the host's public address is set), which lets whoever has it start runs, so only give it to " +
    "where the deliveries come from; with generate_secret, the secret to sign deliveries with is in the result, once.",
  {
    ...scopeFields,
    name: Schema.String,
    trigger: TriggerArg,
    action: ActionArg,
    enabled: optBool("On straight away (default true)"),
    generate_secret: optBool("For a webhook: make a secret that deliveries must be signed with (X-Hub-Signature-256, as GitHub's webhook Secret does)"),
    reason,
    ...guardFields,
  },
  { approval: "automation" },
).annotate(AssistantOnly, true)

export const UpdateAutomation = boardDef(
  "update_automation",
  `Change a project's automation; leave out what to keep. Turning it off (enabled false) or renaming it is done straight away; any other change, including turning it on, asks the user. ${ASKS}`,
  {
    automation_id: AutomationRef,
    ...scopeFields,
    name: optStr(),
    trigger: opt(TriggerArg),
    action: opt(ActionArg),
    enabled: optBool(),
    generate_secret: optBool("For a webhook: a new signing secret, returned once in the result"),
    remove_secret: optBool("For a webhook: stop checking deliveries' signatures"),
    rotate_url: optBool("For a webhook: a new URL (the old one stops working)"),
    reason,
    ...guardFields,
  },
  { approval: "automation" },
).annotate(AssistantOnly, true)

export const DeleteAutomation = boardDef(
  "delete_automation",
  `Delete a project's automation (its run history goes with it; the tasks it made stay). Only when the user asks for it. ${ASKS}`,
  { automation_id: AutomationRef, ...scopeFields, reason: optStr("Why, shown to the user when they're asked to confirm") },
  { approval: "automation" },
).annotate(AssistantOnly, true)

export const RunAutomation = boardDef(
  "run_automation",
  "Run an automation once now, on or off, as its Run now (or, for a webhook, Test) does on the board: a webhook's run is a test delivery of payload (else the latest delivery's body) through its filters and templates, without the signature check, duplicate check or coalescing. Returns the run: its status, detail and task.",
  {
    automation_id: AutomationRef,
    ...scopeFields,
    payload: optAnn(Schema.Unknown, "For a webhook: the test delivery's JSON body"),
    event: optStr("For a webhook: the test delivery's event (X-GitHub-Event), e.g. issues"),
  },
).annotate(AssistantOnly, true)

type TriggerParams = typeof TriggerArg.Type
type ActionParams = typeof ActionArg.Type

const missing = (what: string, name: string) => ToolError.other(`${what}: missing field \`${name}\``)
const sameText = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

const triggerOf = (t: TriggerParams): Effect.Effect<TriggerInput, ToolError> => {
  if (t.kind === "interval")
    return t.every_minutes === undefined
      ? Effect.fail(missing("trigger", "every_minutes"))
      : Effect.succeed({ kind: "interval", every_minutes: t.every_minutes })
  if (t.kind === "daily")
    return t.time === undefined ? Effect.fail(missing("trigger", "time")) : Effect.succeed({ kind: "daily", time: t.time, weekdays: t.weekdays ?? [] })
  if (t.kind === "cron") return t.expr === undefined ? Effect.fail(missing("trigger", "expr")) : Effect.succeed({ kind: "cron", expr: t.expr })
  if (t.kind === "at") return t.at === undefined ? Effect.fail(missing("trigger", "at")) : Effect.succeed({ kind: "at", at: t.at })
  return Effect.succeed({
    kind: "webhook",
    ...(t.filters === undefined ? {} : { filters: t.filters }),
    ...(t.coalesce_seconds === undefined ? {} : { coalesce_seconds: t.coalesce_seconds }),
    ...(t.coalesce_key === undefined ? {} : { coalesce_key: t.coalesce_key }),
  })
}

const wantsRoutines = (caller: LocalCaller, p: { readonly routines?: boolean; readonly project_id?: string; readonly action?: ActionParams }) =>
  p.routines === true || p.action?.kind === "message_assistant" || (given(p.project_id) === null && isAssistants(caller.task))

const guardsOf = (p: {
  readonly active_hours?: GuardsGiven["active_hours"]
  readonly precheck?: string | null
  readonly budget_usd?: number | null
}): GuardsGiven => ({
  ...(p.active_hours === undefined ? {} : { active_hours: p.active_hours }),
  ...(p.precheck === undefined ? {} : { precheck: p.precheck }),
  ...(p.budget_usd === undefined ? {} : { budget_usd: p.budget_usd }),
})

const toldAll = <A, R>(
  self: Effect.Effect<
    A,
    ServiceError | { readonly _tag: "AutomationRefused"; readonly message: string } | { readonly _tag: "AutomationNotFound"; readonly id: string },
    R
  >,
): Effect.Effect<A, ToolError, R> =>
  told(
    Effect.catchTags(self, {
      AutomationRefused: (e) => Effect.fail(ToolError.other(e.message)),
      AutomationNotFound: (e) => Effect.fail(ToolError.notFound(`automation ${e.id}`)),
    }),
  )

export const automationTools = Effect.gen(function* () {
  const reach = yield* makeReach
  const automations = yield* Automations
  const repo = yield* AutomationRepo
  const approvals = yield* AutomationApprovals
  const profileRepo = yield* ProfileRepo

  const ownProfile = (caller: LocalCaller) =>
    Effect.flatMap(profileRepo.get(caller.task.profile_id), (p) =>
      Option.isNone(p) ? ToolError.notFound(`profile ${caller.profile.name}`) : Effect.succeed(p.value),
    )

  const ownRoutines = Effect.fnUntraced(function* (caller: LocalCaller, profile: string | null) {
    const own = yield* ownProfile(caller)
    if (profile !== null && !sameText(profile, own.name) && profile !== own.id) {
      return yield* ToolError.other(`an agent can only use its own profile's routines (${own.name})`)
    }
    return own
  })

  const actionOf = Effect.fnUntraced(function* (
    caller: LocalCaller,
    owner: CreationRequest["owner"],
    a: ActionParams,
    profile: string | null,
  ): Effect.fn.Return<ActionInput, ToolError> {
    if (a.kind === "create_task") {
      if (a.title === undefined) return yield* missing("action", "title")
      return {
        kind: "create_task",
        title: a.title,
        ...(a.description === undefined ? {} : { description: a.description }),
        ...(a.task_type === undefined ? {} : { task_type: a.task_type }),
        ...(a.labels === undefined ? {} : { labels: a.labels }),
        ...(a.claude_config_id === undefined ? {} : { claude_config_id: a.claude_config_id }),
        ...(a.model === undefined ? {} : { model: a.model }),
        ...(a.effort === undefined ? {} : { effort: a.effort }),
        ...(a.status === undefined ? {} : { status: a.status }),
        ...(a.start === undefined ? {} : { start: a.start }),
      }
    }
    if (a.kind === "send_to_task") {
      if (a.task_id === undefined) return yield* missing("action", "task_id")
      if (a.message === undefined) return yield* missing("action", "message")
      let taskId = a.task_id.trim()
      if (owner._tag === "Project") {
        const key = owner.project.key
        taskId = (yield* reach
          .task(caller, taskId, profile)
          .pipe(Effect.mapError((e) => (e.notFound ? ToolError.other(`task ${a.task_id ?? ""} not found in ${key}`) : e)))).id
      }
      return { kind: "send_to_task", task_id: taskId, message: a.message }
    }
    if (a.message === undefined) return yield* missing("action", "message")
    return { kind: "message_assistant", message: a.message, ...(a.mode === undefined ? {} : { mode: a.mode }) }
  })

  const ownerOf = Effect.fnUntraced(function* (
    caller: LocalCaller,
    p: { readonly routines?: boolean; readonly project_id?: string; readonly profile?: string; readonly action?: ActionParams },
  ): Effect.fn.Return<CreationRequest["owner"], ToolError> {
    return wantsRoutines(caller, p)
      ? { _tag: "Profile", profile: yield* ownRoutines(caller, given(p.profile)) }
      : { _tag: "Project", project: yield* reach.projectOrOwn(caller, given(p.project_id), given(p.profile)) }
  })

  const ownerOfStored = Effect.fnUntraced(function* (
    caller: LocalCaller,
    a: StoredAutomation,
    ref: string,
  ): Effect.fn.Return<CreationRequest["owner"], ToolError> {
    if (a.project_id === null) {
      if (a.profile_id !== caller.task.profile_id) return yield* ToolError.notFound(`automation ${ref}`)
      return { _tag: "Profile", profile: yield* ownProfile(caller) }
    }
    const found = yield* reach.project(caller, a.project_id, null).pipe(Effect.option)
    if (Option.isNone(found)) return yield* ToolError.notFound(`automation ${ref}`)
    return { _tag: "Project", project: found.value }
  })

  const resolve = Effect.fnUntraced(function* (
    caller: LocalCaller,
    p: { readonly automation_id: string; readonly routines?: boolean; readonly project_id?: string; readonly profile?: string },
  ) {
    const ref = p.automation_id.trim()
    const byId = yield* repo.get(ref)
    if (byId !== null) return { automation: byId, owner: yield* ownerOfStored(caller, byId, ref) }
    const owner = yield* ownerOf(caller, p)
    const list = owner._tag === "Profile" ? yield* repo.listRoutines(owner.profile.id) : yield* repo.list(owner.project.id)
    const named = list.filter((a) => sameText(a.name, ref))
    const [first] = named
    if (first === undefined) {
      return yield* ToolError.notFound(
        owner._tag === "Profile"
          ? `routine ${ref} (use list_automations with routines=true)`
          : `automation ${ref} in ${owner.project.key} (use list_automations)`,
      )
    }
    if (named.length > 1) {
      return yield* ToolError.other(
        owner._tag === "Profile"
          ? `there are several routines named ${ref}; give its id (see list_automations)`
          : `${owner.project.key} has several automations named ${ref}; give its id (see list_automations)`,
      )
    }
    return { automation: first, owner }
  })

  const listAutomations = threadTool(ListAutomations, (params, caller) =>
    Effect.gen(function* () {
      const owner = yield* ownerOf(caller, params)
      const list = yield* Effect.forEach(
        owner._tag === "Profile" ? yield* repo.listRoutines(owner.profile.id) : yield* repo.list(owner.project.id),
        approvals.json,
        {
          concurrency: 1,
        },
      )
      const time_zone = yield* automations.timeZone
      return owner._tag === "Profile"
        ? { profile: owner.profile.name, routines: list, time_zone }
        : { project: { id: owner.project.id, key: owner.project.key, name: owner.project.name }, automations: list, time_zone }
    }),
  )

  const createAutomation = threadTool(
    CreateAutomation,
    (params, caller) =>
      toldAll(
        approvals.create(
          { run: caller.run, call_id: caller.call_id },
          Effect.gen(function* () {
            const owner = yield* ownerOf(caller, params)
            return {
              owner,
              name: params.name,
              trigger: yield* triggerOf(params.trigger),
              action: yield* actionOf(caller, owner, params.action, given(params.profile)),
              enabled: params.enabled ?? null,
              guards: guardsOf(params),
              generateSecret: params.generate_secret === true,
              reason: given(params.reason),
            }
          }),
        ),
      ),
    { keepNulls: GUARD_NULLS },
  )

  const updateAutomation = threadTool(
    UpdateAutomation,
    (params, caller) =>
      toldAll(
        approvals.update(
          { run: caller.run, call_id: caller.call_id },
          Effect.gen(function* () {
            const { automation, owner } = yield* resolve(caller, params)
            return {
              automation,
              owner,
              name: params.name ?? null,
              trigger: params.trigger === undefined ? null : yield* triggerOf(params.trigger),
              action: params.action === undefined ? null : yield* actionOf(caller, owner, params.action, given(params.profile)),
              enabled: params.enabled ?? null,
              guards: guardsOf(params),
              generateSecret: params.generate_secret === true,
              removeSecret: params.remove_secret === true,
              rotateUrl: params.rotate_url === true,
              reason: given(params.reason),
            }
          }),
        ),
      ),
    { keepNulls: GUARD_NULLS },
  )

  const deleteAutomation = threadTool(DeleteAutomation, (params, caller) =>
    toldAll(
      approvals.delete(
        { run: caller.run, call_id: caller.call_id },
        Effect.map(resolve(caller, params), ({ automation, owner }) => ({ automation, owner, reason: given(params.reason) })),
      ),
    ),
  )

  const runAutomation = threadTool(RunAutomation, (params, caller) =>
    toldAll(
      Effect.flatMap(resolve(caller, params), ({ automation }) => automations.runNow(automation.id, { payload: params.payload, event: given(params.event) })),
    ),
  )

  return { listAutomations, createAutomation, updateAutomation, deleteAutomation, runAutomation }
})
