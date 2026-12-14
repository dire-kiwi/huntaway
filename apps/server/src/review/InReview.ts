import { Clock, Context, Duration, Effect, Layer, Ref, Result, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Timestamp } from "@huntaway/contracts"
import type { Task, TaskId, WatchPullRequests } from "@huntaway/contracts"
import { GIVE_UP, PrWatch } from "../github/PrWatch.ts"
import type { Reader } from "../github/PrWatch.ts"
import { PrWatchRepo } from "../github/PrWatchRepo.ts"
import { COMMENT_WAKES, decideWake, idle, woke } from "../github/prWatch/inReview.ts"
import { failedNews } from "../github/prWatch/pr.ts"
import type { Pr } from "../github/prWatch/pr.ts"
import { targetKey, targetLabel, targetOfUrl } from "../github/prWatch/target.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { commentsPaused, fixChecksMessage, wakeMessage } from "../prompts/pullRequests.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"

export class FixChecksRefused extends Schema.TaggedError<FixChecksRefused, { readonly brand: unique symbol }>()("FixChecksRefused", {
  reason: Schema.Literals(["no_pull_request", "unreadable", "not_open", "nothing_failed"]),
  detail: Schema.String,
}) {}

export const AfterLogs = Context.Reference<Effect.Effect<void>>("huntaway-server/review/InReview/AfterLogs", { defaultValue: () => Effect.void })

export const REVIEW_POLL = "120 seconds"
export const REVIEW_TICK = "15 seconds"

const POLL_MILLIS = Duration.toMillis(Duration.fromInputUnsafe(REVIEW_POLL))
const NEVER = 365 * 24 * 3600 * 1000

interface Watched {
  readonly url: string
  readonly reader: Reader | null
  readonly next: number
  readonly failures: number
}

export class InReview extends Context.Service<InReview>()("huntaway-server/review/InReview", {
  make: Effect.gen(function* () {
    const prWatch = yield* PrWatch
    const repo = yield* PrWatchRepo
    const tasks = yield* TaskRepo
    const runs = yield* Runs
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const config = yield* ServerConfig
    const { tx } = yield* Db
    const random = yield* SecureRandom.SecureRandom
    const watched = yield* Ref.make<ReadonlyMap<TaskId, Watched>>(new Map())

    const newsToWake = Effect.fnUntraced(function* (id: TaskId, mode: WatchPullRequests, key: string, pr: Pr) {
      const before = yield* repo.get(id, key)
      const userWrote =
        before !== null && before.comment_wakes > 0 && before.woke_at !== undefined ? yield* readers.userWroteSince(id, Timestamp.make(before.woke_at)) : false
      const call = `in_review:${yield* random.uuidV4()}`
      const now = yield* nowTimestamp
      const decided = yield* tx(
        Effect.gen(function* () {
          const t = yield* tasks.get(id)
          if (t === null || t.status !== "in_review" || !idle(t)) return null
          const d = decideWake(yield* repo.get(id, key), pr, mode, userWrote, call, now)
          yield* repo.put(id, key, d.row, now)
          return d
        }),
      )
      if (decided?.paused === true) yield* threads.notice(id, "info", commentsPaused(COMMENT_WAKES)).pipe(Effect.ignore)
      return decided?.wake ?? null
    })

    const stillWakes = Effect.fnUntraced(function* (id: TaskId, key: string, call: string) {
      if (yield* runs.isRunning(id)) return false
      const t = yield* tasks.get(id)
      const on = targetOfUrl(t?.pr_url ?? null)
      if (t === null || t.status !== "in_review" || !idle(t) || on === null || targetKey(on) !== key) return false
      const p = (yield* repo.get(id, key))?.pending
      return p !== undefined && p.call_id === call && p.superseded !== true
    })

    const check = Effect.fnUntraced(function* (task: Task, mode: WatchPullRequests, w: Watched, now: number) {
      const failed = (e: string, nextReader = w.reader) =>
        Effect.gen(function* () {
          const failures = w.failures + 1
          yield* Effect.logWarning(`task=${task.id} pr=${w.url} failures=${failures}: watching a pull request in review: ${e}`)
          if (failures === GIVE_UP) {
            yield* threads
              .notice(task.id, "warning", `Watching its pull request while the task is in review failed ${GIVE_UP} times in a row; still trying`, e)
              .pipe(Effect.ignore)
          }
          return { ...w, reader: nextReader, failures, next: now + Math.min(POLL_MILLIS * 2 ** Math.min(failures, 4), POLL_MILLIS * 10) } satisfies Watched
        })
      let reader = w.reader
      if (reader === null) {
        const made = yield* Effect.result(prWatch.readerFor(task, w.url))
        if (Result.isFailure(made)) {
          yield* Effect.logInfo(`task=${task.id} pr=${w.url}: not watching a pull request in review: ${made.failure.reason}`)
          return { ...w, next: now + NEVER } satisfies Watched
        }
        reader = made.success
      }
      const read = yield* Effect.result(prWatch.read(reader))
      if (Result.isFailure(read)) return yield* failed(read.failure.reason)
      const pr = read.success
      const key = targetKey(reader.target)
      const next = pr.state !== "open" ? now + NEVER : now + POLL_MILLIS
      if (pr.state === "open") yield* prWatch.recordChecks(task.id, reader.target, pr.head, pr.checks)
      const done: Watched = { url: w.url, reader, next, failures: 0 }
      const wake = yield* newsToWake(task.id, mode, key, pr)
      if (wake === null) return done
      const logs = wake.news.events.includes("checks_failed")
        ? yield* prWatch.failedLogs(
            reader,
            pr.checks.filter((c) => c.state === "Failed"),
          )
        : []
      yield* yield* AfterLogs
      if (!(yield* stillWakes(task.id, key, wake.call))) return done
      const sent = yield* Effect.result(runs.send(task.id, { text: wakeMessage(wake.news, logs), source: "board", auto: true }))
      if (Result.isFailure(sent)) {
        const why = sent.failure._tag === "SendRefused" ? sent.failure.detail : `task ${sent.failure.id} not found`
        return yield* failed(`couldn't wake the agent: ${why}`, reader)
      }
      const at = yield* nowTimestamp
      yield* prWatch.told(task.id, key, wake.call, (row) => woke(row, wake.commentsOnly, at))
      return done
    })

    const sweep = Effect.gen(function* () {
      if (config.noAgents) return
      const listed = yield* repo.inReview
      const found = new Map((yield* tasks.getMany(listed.map((l) => l.id))).map((t) => [t.id, t] as const))
      const now = yield* Clock.currentTimeMillis
      const before = yield* Ref.get(watched)
      const kept = new Map<TaskId, Watched>()
      const due: Array<readonly [Task, WatchPullRequests, Watched]> = []
      for (const { id, mode } of listed) {
        const task = found.get(id)
        if (task === undefined) continue
        const url = task.pr_url ?? ""
        const was = before.get(id)
        const w: Watched = was !== undefined && was.url === url ? was : { url, reader: null, next: now + POLL_MILLIS, failures: 0 }
        kept.set(id, w)
        if (w.next <= now && idle(task) && !(yield* runs.isRunning(id))) due.push([task, mode, w])
      }
      const checked = yield* Effect.forEach(
        due,
        ([task, mode, w]) =>
          check(task, mode, w, now).pipe(
            Effect.catchCause((cause) =>
              Effect.as(Effect.logError(`task=${task.id}: watching a pull request in review`, cause), { ...w, next: now + POLL_MILLIS }),
            ),
            Effect.map((after) => [task.id, after] as const),
          ),
        { concurrency: 4 },
      )
      for (const [id, after] of checked) kept.set(id, after)
      yield* Ref.set(watched, kept)
    }).pipe(Effect.withSpan("InReview.sweep"))

    const fixChecks = Effect.fn("InReview.fixChecks")(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      const url = task.pr_url?.trim() || null
      if (url === null) return yield* new FixChecksRefused({ reason: "no_pull_request", detail: "this task has no pull request" })
      const reader = yield* prWatch
        .readerFor(task, url)
        .pipe(Effect.mapError((e) => new FixChecksRefused({ reason: "unreadable", detail: `its pull request can't be read: ${e.reason}` })))
      const label = targetLabel(reader.target)
      const pr = yield* prWatch
        .read(reader)
        .pipe(Effect.mapError((e) => new FixChecksRefused({ reason: "unreadable", detail: `${label} couldn't be read: ${e.reason}` })))
      if (pr.state !== "open") return yield* new FixChecksRefused({ reason: "not_open", detail: `${label} is ${pr.state}` })
      yield* prWatch.recordChecks(id, reader.target, pr.head, pr.checks)
      const failed = pr.checks.filter((c) => c.state === "Failed")
      if (failed.length === 0) {
        const pending = pr.checks.filter((c) => c.state === "Pending").length
        return yield* new FixChecksRefused({
          reason: "nothing_failed",
          detail: `no checks have failed on ${label}'s head commit${pending > 0 ? ` (${pending} still running)` : ""}`,
        })
      }
      const logs = yield* prWatch.failedLogs(reader, failed)
      const sent = yield* runs.send(id, { text: fixChecksMessage(pr.number, pr.url, pr.head, failedNews(pr.checks), logs), source: "board" })
      yield* prWatch.toldFailures(id, targetKey(reader.target), pr)
      return sent
    })

    return { sweep, fixChecks }
  }),
}) {
  static readonly layer = Layer.effect(InReview, InReview.make)

  static readonly watcher = Layer.effectDiscard(
    Effect.gen(function* () {
      const inReview = yield* InReview
      yield* inReview.sweep.pipe(
        Effect.catchCause((cause) => Effect.logError("watching pull requests in review", cause)),
        Effect.andThen(Effect.sleep(REVIEW_TICK)),
        Effect.forever,
        Effect.forkScoped,
      )
    }),
  )
}
