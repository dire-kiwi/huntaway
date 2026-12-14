import { Clock, Context, Effect, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { AgentConfigId, AutomationPatch, Invalid, NewAutomation, ProfileId, ProjectId } from "@huntaway/contracts"
import type { Action, ActionInput, ActiveHours, ActiveHoursInput, Profile, Project, Trigger, TriggerInput } from "@huntaway/contracts"
import { deletedMeanwhileMessage, field, isRecord, isSafeMutation, makeApprovalContext, textOf, unreadableApproval } from "../permissions/approvalFlow.ts"
import { NotApproved } from "../permissions/Approvals.ts"
import type { Asker } from "../permissions/Permissions.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import type { StoredAutomation } from "./AutomationRepo.ts"
import { Automations } from "./Automations.ts"
import type { Owner } from "./Automations.ts"
import { sortedJson } from "./delivery.ts"
import { checkAction, checkActiveHours, checkBudget, checkName, checkPrecheck, checkTrigger, hookPath } from "./model.ts"
import { RoutineHost } from "./RoutineHost.ts"
import { nextAfter, timeZoneOf } from "./schedule.ts"

export interface CreationRequest {
  readonly owner: { readonly _tag: "Project"; readonly project: Project } | { readonly _tag: "Profile"; readonly profile: Profile }
  readonly name: string | null
  readonly trigger: TriggerInput | null
  readonly action: ActionInput | null
  readonly enabled: boolean | null
  readonly guards: GuardsGiven
  readonly generateSecret: boolean
  readonly reason: string | null
}

export interface ChangeRequest {
  readonly automation: StoredAutomation
  readonly owner: CreationRequest["owner"]
  readonly name: string | null
  readonly trigger: TriggerInput | null
  readonly action: ActionInput | null
  readonly enabled: boolean | null
  readonly guards: GuardsGiven
  readonly generateSecret: boolean
  readonly removeSecret: boolean
  readonly rotateUrl: boolean
  readonly reason: string | null
}

export interface DeletionRequest {
  readonly automation: StoredAutomation
  readonly owner: CreationRequest["owner"]
  readonly reason: string | null
}

export interface GuardsGiven {
  readonly active_hours?: ActiveHoursInput | null | undefined
  readonly precheck?: string | null | undefined
  readonly budget_usd?: number | null | undefined
}

interface Guards {
  readonly active_hours: ActiveHours | null
  readonly precheck: string | null
  readonly budget_usd: number | null
}

export class AutomationRefused extends Schema.TaggedError<AutomationRefused, { readonly brand: unique symbol }>()("AutomationRefused", {
  message: Schema.String,
}) {}

const sortedObject = (v: Record<string, unknown>): Record<string, unknown> =>
  Object.fromEntries(
    Object.keys(v)
      .toSorted()
      .map((k) => [k, v[k]]),
  )

const what = (tool: string, v: unknown) => {
  const verb = tool.startsWith("create") ? "creating" : tool.startsWith("update") ? "changing" : "deleting"
  return `${verb} the ${isRecord(field(v, "profile")) ? "routine" : "automation"} "${textOf(v, "", "automation", "name")}"`
}

const decodeNew = Schema.decodeUnknownEffect(NewAutomation)
const decodePatch = Schema.decodeUnknownEffect(AutomationPatch)
const notApproved = (message: string) => new NotApproved({ message })

export class AutomationApprovals extends Context.Service<AutomationApprovals>()("huntaway-server/automations/AutomationApprovals", {
  make: Effect.gen(function* () {
    const flow = yield* makeApprovalContext
    const automations = yield* Automations
    const settings = yield* HostSettings
    const configs = yield* AgentConfigRepo
    const host = yield* RoutineHost
    const random = yield* SecureRandom.SecureRandom
    const zone = automations.zone

    const json = Effect.fn("AutomationApprovals.json")(function* (a: StoredAutomation) {
      const shown: Record<string, unknown> = Object.assign({}, yield* automations.wire(a))
      if (a.trigger.kind === "webhook") {
        const url = (yield* settings.get).public_url
        if (url !== null && url !== "") shown["webhook_url"] = `${url.replace(/\/+$/u, "")}${hookPath(a)}`
        else
          shown["webhook_note"] = "hook_path is on this host; the full URL depends on how it's reached from outside (the host's public_url setting isn't set)"
      }
      return shown
    })

    const view = Effect.fnUntraced(function* (id: string, name: string, enabled: boolean, trigger: Trigger, action: Action, signed: boolean, guards: Guards) {
      let target: unknown = null
      let config: unknown = null
      if (action.kind === "send_to_task") {
        const t = yield* flow.taskRepo.get(action.task_id)
        if (t !== null) target = { id: t.id, key: t.key, title: t.title, status: t.status }
      } else if (action.kind === "create_task" && action.claude_config_id !== null) {
        const c = yield* configs.get(AgentConfigId.make(action.claude_config_id))
        if (Option.isSome(c)) config = { id: c.value.id, name: c.value.name, agent: c.value.agent }
      }
      return { id, name, enabled, trigger, action, signed, target, config, ...guards }
    })

    const input = Effect.fnUntraced(function* (
      asker: Asker,
      op: string,
      owner: CreationRequest["owner"],
      automation: Record<string, unknown>,
      extra: Record<string, unknown>,
    ) {
      return sortedObject({
        op,
        task: yield* flow.askedBy(asker),
        automation,
        before: null,
        changes: null,
        time_zone: timeZoneOf(zone, yield* Clock.currentTimeMillis),
        reason: null,
        project: owner._tag === "Project" ? flow.projectRef(owner.project) : null,
        profile: owner._tag === "Profile" ? { id: owner.profile.id, name: owner.profile.name, host: flow.hostName } : null,
        ...extra,
      })
    })

    const actionOf = Effect.fnUntraced(function* (owner: CreationRequest["owner"], given: ActionInput) {
      const checked = yield* Effect.fromResult(checkAction(owner._tag === "Project" ? "project" : "routine", given))
      if (owner._tag === "Project" && checked.kind === "send_to_task") yield* automations.targetTask(owner.project.id, checked.task_id)
      if (owner._tag === "Project" && checked.kind === "create_task") {
        const ref = yield* flow.taskRepo.project(owner.project.id)
        const ids = ref === null ? [] : yield* flow.taskRepo.configs(ref.profile_id, ref)
        if (checked.claude_config_id !== null && !ids.includes(AgentConfigId.make(checked.claude_config_id))) {
          return yield* new Invalid({ field: "action", reason: "claude_config_id must be one of the project's (or profile's) Claude configs" })
        }
        return { ...checked, claude_config_id: checked.claude_config_id ?? ids[0] ?? null } satisfies Action
      }
      return checked
    })

    const guardsOf = Effect.fnUntraced(function* (given: GuardsGiven, was: Guards) {
      return {
        active_hours: given.active_hours === undefined ? was.active_hours : yield* Effect.fromResult(checkActiveHours(given.active_hours)),
        precheck: given.precheck === undefined ? was.precheck : yield* Effect.fromResult(checkPrecheck(given.precheck)),
        budget_usd: given.budget_usd === undefined ? was.budget_usd : yield* Effect.fromResult(checkBudget(given.budget_usd)),
      } satisfies Guards
    })

    const newToken = Effect.map(random.randomBytes(32), (b) => [...b].map((x) => x.toString(16).padStart(2, "0")).join(""))

    const change = Effect.fnUntraced(function* (asker: Asker, v: Readonly<Record<string, unknown>>) {
      const op = textOf(v, "", "op")
      const tool = `${op}_automation`
      const id = textOf(v, "", "automation", "id")
      const name = textOf(v, "", "automation", "name")
      const gone = <E>(e: E): Effect.Effect<never, E | AutomationRefused> =>
        Effect.flatMap(Effect.exit(automations.stored(id)), (found): Effect.Effect<never, E | AutomationRefused> =>
          found._tag === "Failure" ? Effect.fail(new AutomationRefused({ message: deletedMeanwhileMessage("automation", name) })) : Effect.fail(e),
        )
      const approved = yield* flow
        .ask({
          asker,
          kind: "automation",
          tool,
          input: v,
          what: what(tool, v),
          nothing: tool.startsWith("create") ? "created" : "changed",
          onDeny: notApproved,
        })
        .pipe(Effect.catchTag("NotApproved", (e) => (op === "create" ? Effect.fail(e) : gone(e))))
      if (op === "delete") {
        const deleted = yield* automations.delete(id).pipe(Effect.catchTag("AutomationNotFound", gone))
        return { deleted: true, id: deleted.id, name: deleted.name }
      }
      const given = field(approved, "apply")
      const apply: Record<string, unknown> = isRecord(given) ? { ...given } : {}
      const generate = apply["generate_secret"] === true
      delete apply["generate_secret"]
      const secret = generate ? yield* newToken : null
      if (secret !== null) apply["secret"] = secret
      let made: StoredAutomation
      if (op === "create") {
        const profile = field(approved, "profile", "id")
        const owner: Owner =
          typeof profile === "string"
            ? { _tag: "Profile", id: ProfileId.make(profile) }
            : { _tag: "Project", id: ProjectId.make(textOf(approved, "", "project", "id")) }
        made = yield* automations.create(owner, yield* decodeNew(apply).pipe(Effect.mapError(() => unreadableApproval)))
      } else {
        made = yield* automations
          .update(id, yield* decodePatch(apply).pipe(Effect.mapError(() => unreadableApproval)))
          .pipe(Effect.catchTag("AutomationNotFound", gone))
      }
      const out: Record<string, unknown> = Object.assign({}, yield* json(made))
      const asked = field(v, "automation", "action")
      const got = field(approved, "automation", "action")
      if (
        textOf(asked, "", "kind") === "create_task" &&
        textOf(got, "", "kind") === "create_task" &&
        (field(asked, "model") !== field(got, "model") || field(asked, "effort") !== field(got, "effort"))
      ) {
        const model = field(got, "model")
        const effort = field(got, "effort")
        out["approval_note"] =
          `The user picked its tasks' model and effort as they approved it (model ${typeof model === "string" ? model : "default"}, effort ${typeof effort === "string" ? effort : "default"}): keep them.`
      }
      if (secret !== null) {
        out["secret"] = secret
        out["secret_note"] = "Deliveries must be signed with this secret (X-Hub-Signature-256, as GitHub does). It isn't shown again."
      }
      return out
    })

    const saved = (asker: Asker) => Effect.map(flow.saved(asker), Option.filter(isRecord))

    const create = Effect.fn("AutomationApprovals.create")(function* <E>(asker: Asker, request: Effect.Effect<CreationRequest, E>) {
      const before = yield* saved(asker)
      if (Option.isSome(before)) return yield* change(asker, before.value)
      const r = yield* request
      if (r.owner._tag === "Profile") {
        const why = yield* host.elsewhere(r.owner.profile.id)
        if (why !== null) return yield* new AutomationRefused({ message: why })
      }
      const now = yield* Clock.currentTimeMillis
      const name = yield* Effect.fromResult(checkName(r.name))
      if (r.trigger === null) return yield* new Invalid({ field: "trigger", reason: "trigger: missing" })
      if (r.action === null) return yield* new Invalid({ field: "action", reason: "action: missing" })
      const trigger = yield* Effect.fromResult(checkTrigger(r.trigger, now, zone))
      const action = yield* actionOf(r.owner, r.action)
      const guards = yield* guardsOf(r.guards, { active_hours: null, precheck: null, budget_usd: null })
      const enabled = r.enabled ?? true
      if (r.generateSecret && trigger.kind !== "webhook") return yield* new AutomationRefused({ message: "only a webhook can have a secret" })
      if (enabled && trigger.kind === "at" && nextAfter(trigger, now, zone) === null) {
        return yield* new AutomationRefused({ message: "its time (at) has passed: give it one to come" })
      }
      const v = yield* input(asker, "create", r.owner, yield* view("", name, enabled, trigger, action, r.generateSecret, guards), {
        apply: { action, ...guards, enabled, generate_secret: r.generateSecret, name, trigger },
        reason: r.reason,
      })
      return yield* change(asker, v)
    })

    const update = Effect.fn("AutomationApprovals.update")(function* <E>(asker: Asker, request: Effect.Effect<ChangeRequest, E>) {
      const before = yield* saved(asker)
      if (Option.isSome(before)) return yield* change(asker, before.value)
      const r = yield* request
      const a = r.automation
      const now = yield* Clock.currentTimeMillis
      const apply: Record<string, unknown> = {}
      const name = r.name === null ? a.name : yield* Effect.fromResult(checkName(r.name))
      if (name !== a.name) apply["name"] = name
      const trigger = r.trigger === null ? a.trigger : yield* Effect.fromResult(checkTrigger(r.trigger, now, zone))
      if (sortedJson(trigger) !== sortedJson(a.trigger)) apply["trigger"] = trigger
      const action = r.action === null ? a.action : yield* actionOf(r.owner, r.action)
      if (sortedJson(action) !== sortedJson(a.action)) apply["action"] = action
      const was: Guards = { active_hours: a.active_hours, precheck: a.precheck, budget_usd: a.budget_usd }
      const guards = yield* guardsOf(r.guards, was)
      if (sortedJson(guards.active_hours) !== sortedJson(was.active_hours)) apply["active_hours"] = guards.active_hours
      if (guards.precheck !== was.precheck) apply["precheck"] = guards.precheck
      if (guards.budget_usd !== was.budget_usd) apply["budget_usd"] = guards.budget_usd
      const enabled = r.enabled ?? a.enabled
      if (enabled !== a.enabled) apply["enabled"] = enabled
      if ((r.generateSecret || r.rotateUrl) && trigger.kind !== "webhook") {
        return yield* new AutomationRefused({ message: "only a webhook has a secret or a URL" })
      }
      if (r.generateSecret && r.removeSecret) return yield* new AutomationRefused({ message: "generate_secret and remove_secret can't both be true" })
      const hasSecret = a.secret !== null && a.secret !== ""
      if (r.generateSecret) apply["generate_secret"] = true
      else if (r.removeSecret && hasSecret) apply["secret"] = ""
      if (r.rotateUrl) apply["rotate_token"] = true
      const keys = Object.keys(apply)
      if (keys.length === 0) return yield* new AutomationRefused({ message: "nothing to change" })
      if (isSafeMutation(keys, enabled, a.enabled)) {
        const patch: AutomationPatch = { ...(apply["name"] === undefined ? {} : { name }), ...(apply["enabled"] === undefined ? {} : { enabled }) }
        return yield* json(yield* automations.update(a.id, patch))
      }
      const signed = r.generateSecret ? true : r.removeSecret ? false : hasSecret
      const v = yield* input(asker, "update", r.owner, yield* view(a.id, name, enabled, trigger, action, signed, guards), {
        before: yield* view(a.id, a.name, a.enabled, a.trigger, a.action, hasSecret, was),
        changes: keys.toSorted(),
        apply,
        reason: r.reason,
      })
      return yield* change(asker, v)
    })

    const remove = Effect.fn("AutomationApprovals.delete")(function* <E>(asker: Asker, request: Effect.Effect<DeletionRequest, E>) {
      const before = yield* saved(asker)
      if (Option.isSome(before)) return yield* change(asker, before.value)
      const r = yield* request
      const a = r.automation
      const v = yield* input(
        asker,
        "delete",
        r.owner,
        yield* view(a.id, a.name, a.enabled, a.trigger, a.action, a.secret !== null && a.secret !== "", {
          active_hours: a.active_hours,
          precheck: a.precheck,
          budget_usd: a.budget_usd,
        }),
        { reason: r.reason },
      )
      return yield* change(asker, v)
    })

    return { create, update, delete: remove, json }
  }),
}) {
  static readonly layer = Layer.effect(AutomationApprovals, AutomationApprovals.make)
}
