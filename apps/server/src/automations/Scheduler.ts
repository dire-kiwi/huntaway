import { Cause, Clock, Context, Effect, Fiber, FiberSet, Layer, Option, Ref, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Timestamp } from "@huntaway/contracts"
import type { AutomationId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { makeRun } from "./act.ts"
import type { RunSource } from "./act.ts"
import { AutomationRepo } from "./AutomationRepo.ts"
import type { StoredAutomation, StoredRun } from "./AutomationRepo.ts"
import { Automations } from "./Automations.ts"
import { deliveryOf, DeliveryJson } from "./delivery.ts"
import { DEDUPE_DAYS, LATE_GRACE, TICK } from "./model.ts"
import { Routines } from "./Routines.ts"
import { align, DAY, formatLocal, isoOf, MINUTE, nextRun, parseTime } from "./schedule.ts"

const decodeDelivery = Schema.decodeUnknownOption(Schema.fromJsonString(DeliveryJson))

export class Scheduler extends Context.Service<Scheduler>()("huntaway-server/automations/Scheduler", {
  make: Effect.gen(function* () {
    const { tx } = yield* Db
    const repo = yield* AutomationRepo
    const automations = yield* Automations
    const routines = yield* Routines
    const random = yield* SecureRandom.SecureRandom
    const zone = routines.zone
    const running = yield* FiberSet.make<void>()
    const inFlight = yield* Ref.make<ReadonlySet<AutomationId>>(new Set())

    const take = (id: AutomationId) =>
      Ref.modify(inFlight, (all): readonly [boolean, ReadonlySet<AutomationId>] => (all.has(id) ? [false, all] : [true, new Set([...all, id])]))
    const drop = (id: AutomationId) => Ref.update(inFlight, (all) => new Set([...all].filter((x) => x !== id)))

    const claimOne = Effect.fnUntraced(function* (a: StoredAutomation, archived: boolean, now: number) {
      const due = parseTime(a.next_run_at)
      if (a.next_run_at === null || due === null || due > now) return null
      const t = a.trigger
      const [run, next]: readonly [boolean, number | null] =
        t.kind === "interval"
          ? [true, align(t, a.active_hours, due + t.every_minutes * MINUTE > now ? due + t.every_minutes * MINUTE : now + t.every_minutes * MINUTE, zone)]
          : t.kind === "daily" || t.kind === "cron"
            ? [now - due <= LATE_GRACE, nextRun(t, a.active_hours, now, zone)]
            : t.kind === "at"
              ? [true, null]
              : [false, null]
      if (!(yield* take(a.id))) return null
      const id = yield* random.uuidV4()
      const at = Timestamp.make(isoOf(now))
      const dueAt = a.next_run_at
      const claimed = yield* tx(
        Effect.gen(function* () {
          if (!(yield* repo.claim(a.id, dueAt, next === null ? null : isoOf(next), t.kind === "at"))) return null
          if (t.kind === "webhook" || archived) return "none" as const
          const r: StoredRun = {
            ...makeRun(id, a.id, "schedule", run ? "running" : "skipped", at),
            due_at: dueAt,
            ...(run
              ? {}
              : {
                  detail: `Missed: it was due at ${formatLocal(zone, due)}, when the server wasn't running (or the host was asleep). Runs more than 10 minutes late are skipped.`,
                  finished_at: at,
                }),
          }
          yield* repo.insertRun(r)
          return r
        }),
      ).pipe(Effect.tapCause(() => drop(a.id)))
      if (claimed === null || claimed === "none" || !run) {
        yield* drop(a.id)
        if (claimed !== null && claimed !== "none") yield* routines.changed(a)
        return null
      }
      return claimed
    })

    const start = (a: StoredAutomation, runs: ReadonlyArray<StoredRun>, source: RunSource) =>
      FiberSet.run(
        running,
        Effect.forEach(
          runs,
          (r) =>
            automations.runAction(a, r.id, source, r.payload === null ? null : Option.getOrNull(Option.map(decodeDelivery(r.payload), deliveryOf)), r.count),
          { concurrency: 1, discard: true },
        ).pipe(
          Effect.catchCause((cause) => Effect.logError(`automation ${a.id}: running it`, cause)),
          Effect.ensuring(drop(a.id)),
        ),
      )

    const claimDue = (now: number) => {
      const out: Array<readonly [StoredAutomation, StoredRun]> = []
      return Effect.gen(function* () {
        for (const { automation, archived } of yield* repo.scheduled) {
          const r = yield* claimOne(automation, archived, now)
          if (r !== null) out.push([automation, r])
        }
        return out
      }).pipe(Effect.tapCause(() => Effect.forEach(out, ([a]) => drop(a.id), { concurrency: 1, discard: true })))
    }

    const claimBatches = Effect.fnUntraced(function* (now: number) {
      const at = Timestamp.make(isoOf(now))
      const out = new Map<AutomationId, { readonly a: StoredAutomation; readonly runs: Array<StoredRun> }>()
      for (const r of yield* repo.pendingDue(at)) {
        const a = yield* repo.get(r.automation_id)
        const existing = out.get(r.automation_id)
        const runs = a !== null && a.enabled && a.trigger.kind === "webhook"
        const took = runs && existing === undefined ? yield* take(r.automation_id) : false
        if (runs && existing === undefined && !took) continue
        const claimed = yield* repo
          .claimPending(
            r.id,
            runs ? "running" : "skipped",
            runs ? null : "Skipped: the automation was turned off (or isn't a webhook any more) before it ran",
            at,
          )
          .pipe(Effect.tapCause(() => (took ? drop(r.automation_id) : Effect.void)))
        if (a !== null && runs && claimed !== null && existing !== undefined) existing.runs.push(claimed)
        else if (a !== null && runs && claimed !== null && took) out.set(a.id, { a, runs: [claimed] })
        else {
          if (took) yield* drop(r.automation_id)
          if (a !== null) yield* routines.changed(a)
        }
      }
      return [...out.values()]
    })

    const startDue = Effect.fn("Scheduler.startDue")(function* (now: number) {
      const started: Array<Fiber.Fiber<void>> = []
      const due = yield* Effect.exit(claimDue(now))
      if (due._tag === "Success") for (const [a, r] of due.value) started.push(yield* start(a, [r], "schedule"))
      else yield* Effect.logError("checking automations' schedules", due.cause)
      const batches = yield* Effect.exit(claimBatches(now))
      if (batches._tag === "Success") for (const { a, runs } of batches.value) started.push(yield* start(a, runs, "webhook"))
      else yield* Effect.logError("checking automations' coalesced deliveries", batches.cause)
      return started
    })

    return {
      startDue,
      tick: (now: number) => Effect.flatMap(startDue(now), (fibers) => Fiber.joinAll(fibers)).pipe(Effect.asVoid),
      markInterrupted: Effect.flatMap(Clock.currentTimeMillis, (now) => repo.markInterrupted(Timestamp.make(isoOf(now)))),
      prune: Effect.fn("Scheduler.prune")(function* (now: number) {
        yield* repo.prune(Timestamp.make(isoOf(now - DEDUPE_DAYS * DAY)), Timestamp.make(isoOf(now - 2 * DAY)))
        yield* routines.pruneThreads(now)
      }),
    }
  }).pipe(Effect.annotateLogs({ module: "automations" })),
}) {
  static readonly layer = Layer.effect(Scheduler, Scheduler.make)

  static readonly loop = Layer.effectDiscard(
    Effect.gen(function* () {
      const scheduler = yield* Scheduler
      const n = yield* scheduler.markInterrupted
      if (n > 0) yield* Effect.logWarning(`${n} automation run(s) were interrupted by the restart; they aren't run again`)
      yield* Effect.flatMap(Clock.currentTimeMillis, scheduler.startDue).pipe(
        Effect.catchCauseIf(
          (cause) => !Cause.hasInterruptsOnly(cause),
          (cause) => Effect.logError("automations' scheduler", cause),
        ),
        Effect.repeat(Schedule.spaced(TICK)),
        Effect.forkScoped,
      )
      yield* Effect.flatMap(Clock.currentTimeMillis, scheduler.prune).pipe(
        Effect.catchCause((cause) => Effect.logError("pruning automation runs", cause)),
        Effect.repeat(Schedule.spaced("1 hour")),
        Effect.forkScoped,
      )
    }).pipe(Effect.annotateLogs({ module: "automations" })),
  )
}
