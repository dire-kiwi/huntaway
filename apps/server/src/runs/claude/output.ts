import { Cause, Effect, Layer, MutableHashMap, Option, Result, Schema } from "effect"
import type { TaskId } from "@huntaway/contracts"
import { AgentTools } from "../../agents/AgentTools.ts"
import { reportedStyles } from "../../agents/agentTools/outputStyles.ts"
import { INIT_PREFIX } from "../../agents/claude/launch.ts"
import { decodeLine } from "../../agents/claude/lines.ts"
import type { ClaudeLine, LineProblem, ResultLine } from "../../agents/claude/lines.ts"
import { emptyState, isForeignResult, observe, stateFromItems, translate, turnCost } from "../../agents/claude/translate.ts"
import type { LineEffect, Translated, TranslatorState } from "../../agents/claude/translate.ts"
import { ContextMeter } from "../../agents/ContextMeter.ts"
import { nowTimestamp, toJson } from "../../platform/columns.ts"
import { Db } from "../../platform/Db.ts"
import { Usage } from "../../profiles/Usage.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Threads } from "../../threads/Threads.ts"
import { AgentRequests } from "../AgentRequests.ts"
import { BackgroundWork } from "../BackgroundWork.ts"
import { makeOutputCommon } from "../outputShared.ts"
import type { KeptBase } from "../outputShared.ts"
import type { Run } from "../Run.ts"
import { RunDir } from "../RunDir.ts"
import { RunInput } from "../RunInput.ts"
import { RunOutput } from "../RunOutput.ts"
import { RunRepo } from "../RunRepo.ts"
import { RunWaits } from "../RunWaits.ts"
import { TurnHooks } from "../TurnHooks.ts"

interface Kept extends KeptBase<TranslatorState> {
  readonly awaited: string | null
}

interface After {
  readonly kept: Kept
  readonly awaitedBefore: string | null
  readonly effects: ReadonlyArray<LineEffect>
  readonly turnEnded: boolean
  readonly turnStarted: boolean
  readonly cost: number
  readonly row: Run
  readonly fallbackCleared: boolean
}

export const CHUNK_LINES = 64

export const deferrable = (
  line: ClaudeLine,
  done: Pick<After, "awaitedBefore" | "effects" | "turnEnded" | "turnStarted" | "fallbackCleared"> & { readonly kept: Pick<Kept, "awaited"> },
): boolean =>
  (line.type === "assistant" || line.type === "stream_event" || (line.type === "user" && line.isReplay !== true)) &&
  !done.turnEnded &&
  !done.turnStarted &&
  done.awaitedBefore === done.kept.awaited &&
  done.effects.every(
    (e) =>
      e._tag === "TurnStarted" ||
      e._tag === "AgentAt" ||
      e._tag === "PreviewReset" ||
      e._tag === "PreviewText" ||
      (e._tag === "ModelAnswered" && !done.fallbackCleared),
  )

const numbered = (line: ClaudeLine): boolean =>
  line.type === "assistant" ||
  line.type === "user" ||
  line.type === "result" ||
  (line.type === "system" && line.subtype !== "init" && line.subtype !== "background_tasks_changed")

const decodeUuids = Schema.decodeUnknownOption(
  Schema.fromJsonString(Schema.Struct({ user_message_uuids: Schema.optionalKey(Schema.NullOr(Schema.Array(Schema.Unknown))) })),
)

const echoes = (line: ClaudeLine, raw: string, id: string): boolean => {
  if (line.type === "user" && line.isReplay === true && line.uuid === id) return true
  if (!raw.includes(id)) return false
  const uuids = Option.getOrUndefined(decodeUuids(raw))?.user_message_uuids
  return Array.isArray(uuids) && uuids.includes(id)
}

const neverAnswered = (line: ResultLine): boolean =>
  line.is_error === true && typeof line.session_id === "string" && line.duration_api_ms === 0 && (line.total_cost_usd ?? 0) === 0

const CODE_MODE_RESUME_REFUSED = "Failed to resume session: This session was started in Code Mode"
export const codeModeResumeRefused = (line: ResultLine): boolean =>
  Array.isArray(line.errors) && line.errors.some((e) => typeof e === "string" && e.startsWith(CODE_MODE_RESUME_REFUSED))

export const ClaudeOutput = Layer.effect(
  RunOutput,
  Effect.gen(function* () {
    const db = yield* Db
    const threads = yield* Threads
    const repo = yield* RunRepo
    const dir = yield* RunDir
    const tasks = yield* TaskRepo
    const input = yield* RunInput
    const requests = yield* AgentRequests
    const meter = yield* ContextMeter
    const background = yield* BackgroundWork
    const usage = yield* Usage
    const waits = yield* RunWaits
    const agentTools = yield* AgentTools
    const turnHooks = yield* TurnHooks
    const fallbacks = MutableHashMap.empty<TaskId, string | null>()
    const noteFallback = (task: TaskId, to: string | null) => db.sql.afterCommit(Effect.sync(() => MutableHashMap.set(fallbacks, task, to)))

    const rebuild = Effect.fnUntraced(function* (run: Run): Effect.fn.Return<Kept> {
      const stored = yield* threads.stored(run.task_id).pipe(Effect.orElseSucceed(() => ({ entries: [], requests: [], seq: 0 })))
      const metas = new Map(stored.entries.map((e) => [e.item.id, e.meta] as const))
      const state =
        stored.entries.length === 0 && stored.requests.length === 0
          ? emptyState
          : stateFromItems(
              stored.entries.map((e) => e.item),
              stored.requests,
              (id) => metas.get(id),
            )
      return { run: run.id, state, seq: stored.seq, awaited: yield* dir.awaited(run.id) }
    })

    const common = yield* makeOutputCommon<TranslatorState, Kept>({
      rebuild,
      observe,
      preserve: (fresh, base) => ({ ...fresh, awaited: base.awaited }),
    })

    const recordTurn = Effect.fnUntraced(function* (run: Run, line: ResultLine, error: string | null, cost: number, stop: Run["stop"]) {
      const task = yield* tasks.get(run.task_id)
      if (task === null) return
      let dud = false
      if (neverAnswered(line) && task.kind === "task" && stop === "none" && typeof line.session_id === "string") {
        const first = yield* repo.sessionStartedBy(run.task_id, line.session_id)
        const row = yield* repo.get(run.id)
        dud = Option.getOrUndefined(first) === run.id && Option.isSome(row) && row.value.cost_usd - cost === 0
      }
      if (dud) yield* Effect.logInfo(`task=${run.task_id} run=${run.id} session ${line.session_id} was never answered, so the next run starts a new one`)
      const refused = codeModeResumeRefused(line)
      if (refused) {
        yield* Effect.logWarning(`task=${run.task_id} run=${run.id} Claude Code refused to resume Code Mode session ${task.session_id ?? "?"}`)
        yield* threads
          .notice(
            run.task_id,
            "warning",
            "This conversation was started in Claude Code's Code Mode, which this run can't have, so it can't go on. Send your message again to start a new conversation.",
          )
          .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
      }
      const session = dud || refused ? null : typeof line.session_id === "string" ? line.session_id : task.session_id
      yield* common.writeTask(run.task_id, { cost_usd: task.cost_usd + cost, session_id: session })
      yield* common.finishTurnRow(run, stop, error)
    })

    const apply = Effect.fnUntraced(function* (run: Run, line: ClaudeLine, effects: ReadonlyArray<LineEffect>, cost: number, now: Run) {
      let ended = false
      let started = false
      let between = now.between_turns
      let agentAt: string | undefined
      let fallbackCleared = false
      for (const effect of effects) {
        switch (effect._tag) {
          case "SessionStarted":
            yield* common.applySessionStarted(run, effect.sessionId, { code_mode: effect.codeMode })
            break
          case "TurnStarted":
            if (!between) break
            if (effect.from !== "init" || (yield* tasks.steers(run.task_id, run.id)).length === 0) {
              started = yield* input.turnStarted(run.id)
              between = false
            }
            break
          case "TurnEnded":
            if (line.type === "result") {
              yield* recordTurn(run, line, effect.error, cost, now.stop)
              between = true
            }
            ended = true
            break
          case "Echoed":
            if (effect.uuid !== null && (yield* input.steered(run, effect.uuid))) between = false
            break
          case "AgentAt":
            agentAt = effect.uuid
            break
          case "ModelFallback": {
            const at = yield* nowTimestamp
            yield* common.writeTask(run.task_id, { model_fallback: { from: effect.from, to: effect.to, reason: effect.reason, at } })
            yield* noteFallback(run.task_id, effect.to)
            break
          }
          case "ModelAnswered": {
            let to = Option.getOrUndefined(MutableHashMap.get(fallbacks, run.task_id))
            if (to === undefined) {
              to = (yield* tasks.get(run.task_id))?.model_fallback?.to ?? null
              MutableHashMap.set(fallbacks, run.task_id, to)
            }
            if (to !== null && to !== effect.model) {
              yield* common.writeTask(run.task_id, { model_fallback: null })
              yield* noteFallback(run.task_id, null)
              fallbackCleared = true
            }
            break
          }
          case "PreviewReset":
          case "PreviewText":
          case "RateLimit":
          case "Compacted":
            break
        }
      }
      return { ended, started, agentAt, fallbackCleared }
    })

    const initAnswered = Effect.fnUntraced(function* (run: Run, line: Extract<ClaudeLine, { readonly type: "control_response" }>) {
      const id = line.response.request_id
      if (id === undefined || !id.startsWith(INIT_PREFIX)) return
      if (line.response.subtype === "success") {
        const styles = reportedStyles(line.response.response)
        if (styles !== null) yield* agentTools.recordOutputStyles(run.task_id, styles)
        return
      }
      const why = typeof line.response.error === "string" && line.response.error !== "" ? line.response.error : "no reason given"
      yield* Effect.logWarning(`task=${run.task_id} run=${run.id} Claude Code refused the board's tools: ${why}`)
      yield* threads
        .notice(run.task_id, "warning", `Claude Code didn't take the board's tools (${why}), so this run goes on without them.`)
        .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
    })

    const previews = Effect.fnUntraced(function* (run: Run, effects: ReadonlyArray<LineEffect>) {
      for (const effect of effects) {
        if (effect._tag === "PreviewReset") yield* threads.endPreview(run.task_id)
        else if (effect._tag === "PreviewText") yield* threads.preview(run.task_id, effect.text)
      }
    })

    const recordIn = Effect.fnUntraced(function* (run: Run, line: ClaudeLine, raw: string, end: number, prev: After | null) {
      let now: Run
      if (prev !== null) now = prev.row
      else {
        const row = yield* repo.get(run.id)
        if (Option.isNone(row) || !row.value.isLive) {
          yield* repo.saveOffset(run.id, end)
          return null
        }
        now = row.value
      }
      const before = prev !== null ? prev.kept : yield* common.current(run)
      const awaited = before.awaited !== null && echoes(line, raw, before.awaited) ? null : before.awaited
      if (line.type === "result" && isForeignResult(line, { sawResult: now.saw_result, awaiting: awaited !== null })) {
        yield* Effect.logInfo(`run=${run.id} a result of another turn than its prompt's, before it took the prompt in`)
        yield* repo.saveOffset(run.id, end)
        return {
          kept: { ...before, awaited },
          awaitedBefore: before.awaited,
          effects: [],
          turnEnded: false,
          turnStarted: false,
          cost: 0,
          row: now,
          fallbackCleared: false,
        }
      }
      const at = yield* nowTimestamp
      const total = line.type === "result" ? turnCost(line) : null
      const cost = total === null ? 0 : yield* repo.addCost(run.id, total.session, total.total, total.counted)
      const turn = { cost, stopping: now.stop === "requested", compact: run.kind === "compact" }
      let made: Translated
      let seq = before.seq
      if (numbered(line)) {
        let translated: Translated | null = null
        const written = yield* threads.writeFromRun(run.task_id, (writeNo) => {
          translated = translate(before.state, line, { writeNo, at, turn })
          return { events: translated.events, metas: translated.metas }
        })
        if (translated === null) return yield* Effect.die(`run=${run.id} the line was not translated`)
        made = translated
        seq = written.saved.at(-1)?.seq ?? seq
      } else made = translate(before.state, line, { writeNo: 0, at, turn })
      for (const warning of made.warnings) yield* Effect.logWarning(`run=${run.id} ${warning.code}: ${warning.text}`)
      const { ended: turnEnded, started: turnStarted, agentAt, fallbackCleared } = yield* apply(run, line, made.effects, cost, now)
      yield* waits.line(run, line)
      if (line.type === "control_response") yield* initAnswered(run, line)
      if (line.type === "system" && line.subtype === "init") yield* agentTools.recordSeen(run.task_id, line)
      yield* repo.saveOffset(run.id, end, agentAt === undefined ? undefined : { agent_at: agentAt })
      if (made.effects.some((e) => e._tag === "PreviewReset" || e._tag === "PreviewText")) yield* db.sql.afterCommit(previews(run, made.effects))
      return {
        kept: { run: run.id, state: made.state, seq, awaited },
        awaitedBefore: before.awaited,
        effects: made.effects,
        turnEnded,
        turnStarted,
        cost,
        row: now,
        fallbackCleared,
      }
    })

    const follow = Effect.fnUntraced(function* (run: Run, line: ClaudeLine, done: After) {
      common.setKept(run.task_id, done.kept)
      if (done.awaitedBefore !== null && done.kept.awaited === null) {
        yield* dir.setAwaited(run.id, null).pipe(Effect.catch((e) => Effect.logWarning(`run=${run.id} forgetting its awaited prompt: ${e.reason}`)))
      }
      for (const effect of done.effects) {
        if (effect._tag === "RateLimit") {
          const config = yield* common.configOf(run)
          if (config !== null) yield* usage.onRateLimit(config, line.type === "rate_limit_event" ? line : effect.info)
        } else if (effect._tag === "Compacted") yield* meter.onCompacted(run, effect.metadata)
        else if (effect._tag === "Echoed" && effect.taskNotification !== null) yield* input.tookIn(run, effect.taskNotification)
      }
      if (line.type === "assistant") {
        yield* background.onAssistant(run, line)
        yield* meter.onAssistant(run, line)
      }
      if (line.type === "system" && line.subtype === "task_started") yield* background.started(run, line)
      if (line.type === "system" && line.subtype === "background_tasks_changed") yield* input.backgroundChanged(run, line.tasks ?? [])
      if (done.turnStarted || done.effects.some((e) => e._tag === "TurnEnded" || e._tag === "Echoed")) yield* background.sync(run.id)
      if (line.type === "control_response") {
        yield* input.onStopResponse(run, line.response.request_id, line.response.subtype === "success")
        yield* meter.onControlResponse(run.task_id, line)
      }
      if (line.type === "result" && done.turnEnded) {
        yield* meter.onResult(run.task_id, line)
        const ask = yield* meter.requestLine
        yield* dir.appendInput(run.id, ask).pipe(Effect.catch((e) => Effect.logWarning(`run=${run.id} asking for its context: ${e.reason}`)))
        yield* meter.recordTurn(run, done.cost)
        if (line.api_error === "usage_limit_reached") {
          const config = yield* common.configOf(run)
          if (config !== null) yield* common.markLimitReset(run, config)
        }
        yield* turnHooks.turnEnded(run.task_id, { compact: run.kind === "compact" })
      }
      if (line.type === "user" && typeof line.message.content !== "string" && line.message.content.some((b) => b.type === "tool_result")) {
        yield* turnHooks.toolDone(run.task_id)
      }
      if (line.type === "control_request") yield* requests.handle(run, line)
      else if (line.type === "control_cancel_request") yield* requests.cancel(run, line.request_id)
    })

    const skip = Effect.fnUntraced(function* (run: Run, problem: LineProblem, end: number) {
      if (problem._tag === "Malformed" || problem._tag === "Unknown" || problem._tag === "NotJson") {
        yield* Effect.logWarning(`run=${run.id} skipping a line of its output: ${problem._tag}${"type" in problem ? ` ${yield* toJson(problem.type)}` : ""}`)
      }
      return yield* repo.saveOffset(run.id, end)
    })

    const handle = Effect.fnUntraced(function* (run: Run, raw: string, end: number) {
      const decoded = decodeLine(raw)
      if (Result.isFailure(decoded)) return yield* skip(run, decoded.failure, end)
      const line = decoded.success
      return yield* common.commitLine(run, db.tx(recordIn(run, line, raw, end, null)), (done) => follow(run, line, done), line.type === "result")
    })

    const one = (run: Run, line: string, end: number) => common.guardLine(run, end, handle(run, line, end))

    const chunk = Effect.fnUntraced(function* (run: Run, lines: ReadonlyArray<readonly [line: string, end: number]>) {
      let from = 0
      while (from < lines.length) {
        const start = from
        const applied = yield* db
          .tx(
            Effect.gen(function* () {
              const done: Array<readonly [ClaudeLine, After]> = []
              let prev: After | null = null
              let next = start
              for (const [raw, end] of lines.slice(start, start + CHUNK_LINES)) {
                next += 1
                const decoded = decodeLine(raw)
                if (Result.isFailure(decoded)) {
                  yield* skip(run, decoded.failure, end)
                  continue
                }
                const after: After | null = yield* recordIn(run, decoded.success, raw, end, prev)
                if (after === null) break
                done.push([decoded.success, after])
                if (!deferrable(decoded.success, after)) break
                prev = after
              }
              return { done, next }
            }),
          )
          .pipe(
            Effect.catchCauseIf(
              (cause) => !Cause.hasInterruptsOnly(cause),
              () => Effect.succeed(null),
            ),
          )
        if (applied !== null) {
          for (const [line, after] of applied.done) {
            yield* follow(run, line, after)
            if (after.turnEnded) yield* input.turnEnded(run)
          }
          from = applied.next
        } else {
          const [raw, end] = lines[start] ?? ["", 0]
          yield* one(run, raw, end)
          from = start + 1
        }
      }
    })

    return RunOutput.of({
      released: (run) =>
        Effect.sync(() => {
          common.releaseKept(run)
          MutableHashMap.remove(fallbacks, run.task_id)
        }),
      handle: (run, line, end) => one(run, line, end).pipe(Effect.annotateLogs({ module: "runs" })),
      handleChunk: (run, lines) =>
        chunk(run, lines).pipe(
          Effect.catchCauseIf(
            (cause) => !Cause.hasInterruptsOnly(cause),
            (cause) => Effect.logError(`run=${run.id} handling its output failed`, cause),
          ),
          Effect.annotateLogs({ module: "runs" }),
        ),
    })
  }),
)
