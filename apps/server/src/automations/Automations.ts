import { Clock, Context, Effect, Fiber, FiberSet, Layer, Option, Ref, Schema } from "effect"
import { Digest, Mac, SecureRandom } from "effect/crypto"
import { ChildProcessSpawner } from "effect/process"
import { AgentConfigId, AutomationId, Conflict, Invalid } from "@huntaway/contracts"
import type {
  Action,
  ActionInput,
  ActiveHours,
  Automation,
  AutomationList,
  AutomationPatch,
  AutomationRun,
  AutomationRuns,
  NewAutomation,
  ProfileId,
  ProjectId,
  Trigger,
} from "@huntaway/contracts"
import { Permissions } from "../permissions/Permissions.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { ProjectNotFound } from "../projects/Projects.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { act, makeRun } from "./act.ts"
import type { ActDeps, RunSource } from "./act.ts"
import { AutomationRepo } from "./AutomationRepo.ts"
import type { StoredAutomation, StoredRun } from "./AutomationRepo.ts"
import { deliveryOf, DeliveryJson, eventOf, signatureBytes, sortedJson, testDelivery } from "./delivery.ts"
import type { Delivery } from "./delivery.ts"
import { checkAction, checkActiveHours, checkBudget, checkName, checkPrecheck, checkSecret, checkTrigger, hookPath, KEEP_RECENT } from "./model.ts"
import { receiveDelivery } from "./receive.ts"
import type { Raw } from "./receive.ts"
import { RoutineHost } from "./RoutineHost.ts"
import { Routines } from "./Routines.ts"
import { isoOf, nextRun, timeZoneOf } from "./schedule.ts"

export class AutomationNotFound extends Schema.TaggedError<AutomationNotFound, { readonly brand: unique symbol }>()("AutomationNotFound", {
  id: Schema.String,
}) {}

export { TooManyWaiting } from "./receive.ts"
export type Owner = { readonly _tag: "Project"; readonly id: ProjectId } | { readonly _tag: "Profile"; readonly id: ProfileId }
export interface TestDelivery {
  readonly payload?: unknown
  readonly event?: string | null | undefined
}

const decodeDelivery = Schema.decodeUnknownOption(Schema.fromJsonString(DeliveryJson))
const same = (a: unknown, b: unknown) => sortedJson(a) === sortedJson(b)

export class Automations extends Context.Service<Automations>()("huntaway-server/automations/Automations", {
  make: Effect.gen(function* () {
    const repo = yield* AutomationRepo
    const routines = yield* Routines
    const host = yield* RoutineHost
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const taskRepo = yield* TaskRepo
    const permissions = yield* Permissions
    const random = yield* SecureRandom.SecureRandom
    const mac = yield* Mac.Mac
    const digest = yield* Digest.Digest
    const { tx } = yield* Db
    const tasks = yield* Tasks
    const runsService = yield* Runs
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const config = yield* ServerConfig
    const background = yield* FiberSet.make<StoredRun | null>()
    const starting = yield* Ref.make<ReadonlySet<string>>(new Set())
    const zone = routines.zone

    const stored = Effect.fn("Automations.stored")(function* (id: string) {
      const a = yield* repo.get(id)
      return a !== null ? a : yield* new AutomationNotFound({ id })
    })

    const runWire = Effect.fn("Automations.runWire")(function* (r: StoredRun) {
      const { agent_run_id: _a, batch_key: _b, payload: _p, ...shown } = r
      let cost = r.cost_usd
      const t = r.task_id === null ? null : yield* taskRepo.get(r.task_id)
      const task: AutomationRun["task"] = t === null ? undefined : { key: t.key, title: t.title, status: t.status, running: t.running }
      if (cost === null && t !== null && t.kind === "task" && t.task_type === "routine") cost = t.cost_usd
      if (cost === null) cost = yield* repo.shareSoFar(r.id)
      return { ...shown, cost_usd: cost, ...(task === undefined ? {} : { task }) } satisfies AutomationRun
    })

    const wire = Effect.fn("Automations.wire")(function* (a: StoredAutomation) {
      const last = (yield* repo.runs(a.id, 1))[0]
      const { token: _t, secret, ...shown } = a
      return {
        ...shown,
        cost_usd: yield* repo.spent(a.id, null),
        cost_today_usd: yield* routines.spentToday(a.id, yield* Clock.currentTimeMillis),
        ...(a.trigger.kind === "webhook" ? { hook_path: hookPath(a), has_secret: secret !== null && secret !== "" } : {}),
        last_run: last === undefined ? null : yield* runWire(last),
      } satisfies Automation
    })

    const timeZone = Effect.map(Clock.currentTimeMillis, (t) => timeZoneOf(zone, t))

    const list = Effect.fn("Automations.list")(function* (owner: Owner) {
      let found: ReadonlyArray<StoredAutomation>
      if (owner._tag === "Project") {
        if (Option.isNone(yield* projects.get(owner.id))) return yield* new ProjectNotFound({ id: owner.id })
        found = yield* repo.list(owner.id)
      } else {
        if (Option.isNone(yield* profiles.get(owner.id))) return yield* new ProfileNotFound({ id: owner.id })
        found = yield* repo.listRoutines(owner.id)
      }
      return { automations: yield* Effect.forEach(found, wire, { concurrency: 1 }), time_zone: yield* timeZone } satisfies AutomationList
    })

    const targetTask = Effect.fn("Automations.targetTask")(function* (project: ProjectId, id: string) {
      const t = yield* taskRepo.get(id)
      if (t === null) return yield* new Invalid({ field: "action", reason: "task not found" })
      if (t.kind === "task" && t.project_id === project) return t
      return yield* new Invalid({ field: "action", reason: "an automation can only send messages to tasks in its own project" })
    })

    const action = Effect.fnUntraced(function* (owner: Owner, input: ActionInput) {
      const checked = yield* Effect.fromResult(checkAction(owner._tag === "Project" ? "project" : "routine", input))
      if (owner._tag === "Profile" || checked.kind === "message_assistant") return checked
      if (checked.kind === "send_to_task") return { ...checked, task_id: (yield* targetTask(owner.id, checked.task_id)).id } satisfies Action
      const ref = yield* taskRepo.project(owner.id)
      if (ref === null) return yield* new Invalid({ field: "action", reason: "the project is gone" })
      const configs = yield* taskRepo.configs(ref.profile_id, ref)
      if (checked.claude_config_id !== null && !configs.includes(AgentConfigId.make(checked.claude_config_id))) {
        return yield* new Invalid({ field: "action", reason: "claude_config_id must be one of the project's (or profile's) Claude configs" })
      }
      return { ...checked, claude_config_id: checked.claude_config_id ?? configs[0] ?? null } satisfies Action
    })

    const firstRun = (trigger: Trigger, active: ActiveHours | null, at: number): Effect.Effect<string | null, Invalid> => {
      const next = nextRun(trigger, active, at, zone)
      if (next === null && trigger.kind === "at") return Effect.fail(new Invalid({ field: "trigger", reason: "its time (at) has passed: give it one to come" }))
      if (next === null && trigger.kind !== "webhook") {
        return Effect.fail(new Invalid({ field: "active_hours", reason: "its schedule never falls in its active hours, so it would never run" }))
      }
      return Effect.succeed(next === null ? null : isoOf(next))
    }

    const newToken = Effect.map(random.randomBytes(32), (b) => [...b].map((x) => x.toString(16).padStart(2, "0")).join(""))

    const create = Effect.fn("Automations.create")(function* (owner: Owner, input: NewAutomation) {
      const t = yield* Clock.currentTimeMillis
      let profile: ProfileId
      if (owner._tag === "Project") {
        const p = yield* projects.get(owner.id)
        if (Option.isNone(p)) return yield* new ProjectNotFound({ id: owner.id })
        profile = p.value.profile_id
      } else {
        if (Option.isNone(yield* profiles.get(owner.id))) return yield* new ProfileNotFound({ id: owner.id })
        const why = yield* host.elsewhere(owner.id)
        if (why !== null) return yield* new Conflict({ reason: "in_use", detail: why })
        profile = owner.id
      }
      const name = yield* Effect.fromResult(checkName(input.name))
      const trigger = yield* Effect.fromResult(checkTrigger(input.trigger, t, zone))
      const act_ = yield* action(owner, input.action)
      const enabled = input.enabled ?? true
      const secret = yield* Effect.fromResult(checkSecret(input.secret))
      const active = yield* Effect.fromResult(checkActiveHours(input.active_hours))
      const precheck = yield* Effect.fromResult(checkPrecheck(input.precheck))
      const budget = yield* Effect.fromResult(checkBudget(input.budget_usd))
      const at = yield* nowTimestamp
      const a: StoredAutomation = {
        id: AutomationId.make(yield* random.uuidV4()),
        profile_id: profile,
        project_id: owner._tag === "Project" ? owner.id : null,
        name,
        enabled,
        trigger,
        action: act_,
        token: yield* newToken,
        secret,
        next_run_at: enabled ? yield* firstRun(trigger, active, t) : null,
        last_run_at: null,
        active_hours: active,
        precheck,
        budget_usd: budget,
        created_at: at,
        updated_at: at,
      }
      yield* repo.insert(a, sortedJson(trigger), sortedJson(act_))
      yield* routines.changed(a)
      return a
    })

    const update = Effect.fn("Automations.update")(function* (id: string, patch: AutomationPatch) {
      const t = yield* Clock.currentTimeMillis
      const a = yield* stored(id)
      const owner: Owner = a.project_id === null ? { _tag: "Profile", id: a.profile_id } : { _tag: "Project", id: a.project_id }
      if (owner._tag === "Project" && Option.isNone(yield* projects.get(owner.id))) return yield* new ProjectNotFound({ id: owner.id })
      const name = patch.name === undefined ? a.name : yield* Effect.fromResult(checkName(patch.name))
      const trigger = patch.trigger === undefined ? a.trigger : yield* Effect.fromResult(checkTrigger(patch.trigger, t, zone))
      const act_ = patch.action === undefined ? a.action : yield* action(owner, patch.action)
      const enabled = patch.enabled ?? a.enabled
      const secret = patch.secret === undefined ? a.secret : yield* Effect.fromResult(checkSecret(patch.secret))
      const token = patch.rotate_token === true ? yield* newToken : a.token
      const active = patch.active_hours === undefined ? a.active_hours : yield* Effect.fromResult(checkActiveHours(patch.active_hours))
      const precheck = patch.precheck === undefined ? a.precheck : yield* Effect.fromResult(checkPrecheck(patch.precheck))
      const budget = patch.budget_usd === undefined ? a.budget_usd : yield* Effect.fromResult(checkBudget(patch.budget_usd))
      const next = !enabled
        ? null
        : enabled !== a.enabled || !same(trigger, a.trigger) || !same(active, a.active_hours)
          ? yield* firstRun(trigger, active, t)
          : a.next_run_at
      yield* repo.update(
        a.id,
        {
          name,
          enabled,
          trigger: sortedJson(trigger),
          action: sortedJson(act_),
          secret,
          token,
          next_run_at: next,
          active_hours: active === null ? null : sortedJson(active),
          precheck,
          budget_usd: budget,
        },
        yield* nowTimestamp,
      )
      const after = yield* stored(id)
      yield* routines.changed(after)
      return after
    })

    const remove = Effect.fn("Automations.delete")(function* (id: string) {
      const a = yield* stored(id)
      yield* repo.delete(a.id)
      yield* permissions.expireFor({ _tag: "Automation", automation: a.id })
      yield* routines.changed(a)
      return a
    })

    const signed = Effect.fn("Automations.signed")(function* (secret: string, body: Uint8Array, signature: string | null) {
      const tag = signatureBytes(signature)
      if (tag === null) return false
      const key = yield* Mac.key(Mac.hmacSha256, new TextEncoder().encode(secret)).pipe(Effect.orDie)
      return yield* mac.verify(key, tag, body).pipe(Effect.orElseSucceed(() => false))
    })

    const deps: ActDeps = {
      repo,
      routines,
      host,
      tasks,
      runs: runsService,
      projects,
      spawner,
      agentEnv: config.agentEnv,
      home: config.home,
      starting,
      zone,
      targetTask,
    }
    const newId = random.uuidV4()
    const runAction = (a: StoredAutomation, run: string, source: RunSource, delivery: Delivery | null, count: number) =>
      act(deps, a, run, source, delivery, count)
    const spawnAction = (a: StoredAutomation, run: string, source: RunSource, delivery: Delivery | null, count: number) =>
      FiberSet.run(background, runAction(a, run, source, delivery, count))
    const bodyId = (body: Uint8Array) => Effect.map(digest.digestHex(Digest.sha256, body), (hex) => `body-sha256:${hex}`)
    const receive = (a: StoredAutomation, delivery: Delivery, raw: Raw | null) =>
      receiveDelivery({ repo, routines, tx, zone, newId, signed, bodyId, spawn: spawnAction }, a, delivery, raw)

    const latestDelivery = Effect.fnUntraced(function* (id: AutomationId) {
      const payload = yield* repo.latestPayload(id)
      return payload === null ? null : Option.getOrNull(Option.map(decodeDelivery(payload), deliveryOf))
    })

    const runNow = Effect.fn("Automations.runNow")(function* (id: string, test: TestDelivery) {
      const a = yield* stored(id)
      if (a.trigger.kind === "webhook") {
        const given = test.payload !== undefined && test.payload !== null ? testDelivery(test.payload) : ((yield* latestDelivery(a.id)) ?? testDelivery({}))
        const headers: Record<string, unknown> = { ...given.headers }
        const e = test.event?.trim() ?? ""
        if (e !== "") headers["x-github-event"] = e
        for (const h of ["x-github-delivery", "x-delivery-id", "idempotency-key"]) delete headers[h]
        return yield* runWire(yield* receive(a, { ...given, headers }, null).pipe(Effect.catchTag("TooManyWaiting", Effect.die)))
      }
      const run = makeRun(yield* newId, a.id, "manual", "running", yield* nowTimestamp)
      yield* repo.insertRun(run)
      return yield* runWire((yield* Fiber.join(yield* spawnAction(a, run.id, "manual", null, 1))) ?? run)
    })

    const runs = Effect.fn("Automations.runs")(function* (id: string) {
      const a = yield* stored(id)
      const shown = yield* Effect.forEach(yield* repo.runs(a.id, KEEP_RECENT), runWire, { concurrency: 1 })
      const d = yield* latestDelivery(a.id)
      return { runs: shown, latest_delivery: d === null ? null : { body: d.body, event: eventOf(d) } } satisfies AutomationRuns
    })

    return {
      list,
      get: (id: string) => Effect.flatMap(stored(id), wire),
      stored,
      create,
      update,
      delete: remove,
      runNow,
      runs,
      wire,
      runWire,
      receive,
      signed,
      runAction,
      spawnAction,
      targetTask,
      timeZone,
      zone,
      idle: FiberSet.awaitEmpty(background),
    }
  }),
}) {
  static readonly layer = Layer.effect(Automations, Automations.make)
}
