import { Effect, Layer, MutableHashMap, Option, Result } from "effect"
import type { RunId } from "@huntaway/contracts"
import { decodeLine } from "../../agents/codex/lines.ts"
import type { CodexLine, LineProblem } from "../../agents/codex/lines.ts"
import { planType, rateLimits } from "../../agents/codex/queries.ts"
import { requestId } from "../../agents/codex/requests.ts"
import { emptyState, numbered, observe, stateFromItems, translate } from "../../agents/codex/translate.ts"
import type { CodexEffect, CodexLineContext, CodexState, Translated } from "../../agents/codex/translate.ts"
import { ContextMeter } from "../../agents/ContextMeter.ts"
import { nowTimestamp, toJson } from "../../platform/columns.ts"
import { Db } from "../../platform/Db.ts"
import { Usage } from "../../profiles/Usage.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Threads } from "../../threads/Threads.ts"
import { AgentRequests } from "../AgentRequests.ts"
import { makeOutputCommon } from "../outputShared.ts"
import type { KeptBase } from "../outputShared.ts"
import type { Run } from "../Run.ts"
import { RunDir } from "../RunDir.ts"
import { RunInput } from "../RunInput.ts"
import { RunOutput } from "../RunOutput.ts"
import type { RunOutputShape } from "../RunOutput.ts"
import { RunRepo } from "../RunRepo.ts"
import { RunWaits } from "../RunWaits.ts"
import { TurnHooks } from "../TurnHooks.ts"

type Kept = KeptBase<CodexState>

interface After {
  readonly kept: Kept
  readonly effects: ReadonlyArray<CodexEffect>
  readonly turnEnded: boolean
}

const ended = (status: string): "completed" | "failed" | "stopped" | null =>
  status === "completed" || status === "failed" || status === "stopped" ? status : null

export const makeCodexOutput = Effect.gen(function* () {
  const db = yield* Db
  const threads = yield* Threads
  const repo = yield* RunRepo
  const tasks = yield* TaskRepo
  const input = yield* RunInput
  const requests = yield* AgentRequests
  const meter = yield* ContextMeter
  const usage = yield* Usage
  const waits = yield* RunWaits
  const turnHooks = yield* TurnHooks

  const rebuild = Effect.fnUntraced(function* (run: Run): Effect.fn.Return<Kept> {
    const stored = yield* threads.stored(run.task_id).pipe(Effect.orElseSucceed(() => ({ entries: [], requests: [], seq: 0 })))
    const state = stored.entries.length === 0 ? emptyState : stateFromItems(stored.entries.map((e) => e.item))
    return { run: run.id, state, seq: stored.seq }
  })

  const common = yield* makeOutputCommon<CodexState, Kept>({ rebuild, observe })

  const apply = Effect.fnUntraced(function* (run: Run, effects: ReadonlyArray<CodexEffect>, now: Run) {
    let agentAt: string | undefined
    let turnEnded = false
    for (const effect of effects) {
      switch (effect._tag) {
        case "SessionStarted":
          yield* common.applySessionStarted(run, effect.sessionId)
          break
        case "TurnStarted":
          agentAt = effect.turnId
          break
        case "TurnEnded":
          yield* common.finishTurnRow(run, now.stop, effect.error, now)
          yield* waits.over(run.task_id, run.id)
          turnEnded = true
          break
        case "Echoed":
          yield* input.steered(run, effect.uuid)
          break
        case "Working":
          yield* waits.over(run.task_id, run.id)
          break
        case "Notice":
          yield* threads
            .notice(run.task_id, "warning", effect.text, ...(effect.detail === null ? [] : [effect.detail]))
            .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
          break
        case "BoardToolsRefused":
          yield* repo.update(run.id, { board_tools: false })
          break
        case "PreviewReset":
        case "PreviewText":
        case "SubagentEnded":
        case "RateLimits":
        case "TokenUsage":
        case "Compacted":
        case "ToolDone":
          break
      }
    }
    return { agentAt, turnEnded }
  })

  const write = Effect.fnUntraced(function* (run: Run, line: CodexLine, before: Kept, ctx: Omit<CodexLineContext, "writeNo">) {
    if (numbered(line)) {
      let translated: Translated | null = null
      const written = yield* threads.writeFromRun(run.task_id, (writeNo) => {
        translated = translate(before.state, line, { ...ctx, writeNo })
        return { events: translated.events, metas: translated.metas }
      })
      if (translated === null) return yield* Effect.die(`run=${run.id} the line was not translated`)
      return { made: translated, seq: written.saved.at(-1)?.seq ?? before.seq }
    }
    const made = translate(before.state, line, { ...ctx, writeNo: 0 })
    if (made.events.length === 0) return { made, seq: before.seq }
    const saved = yield* threads.appendFromAgent(run.task_id, made.events, made.metas).pipe(Effect.orElseSucceed(() => []))
    return { made, seq: saved.at(-1)?.seq ?? before.seq }
  })

  const record = Effect.fnUntraced(function* (run: Run, line: CodexLine, end: number) {
    const row = yield* repo.get(run.id)
    if (Option.isNone(row) || !row.value.isLive) {
      yield* repo.saveOffset(run.id, end)
      return null
    }
    const now = row.value
    const before = yield* common.current(run)
    const task = yield* tasks.get(run.task_id)
    const ctx = {
      session: task?.session_id ?? null,
      compact: run.kind === "compact",
      at: yield* nowTimestamp,
      stopping: now.stop === "requested",
      sawResult: now.saw_result,
    }
    const { made, seq } = yield* write(run, line, before, ctx)
    for (const warning of made.warnings) yield* Effect.logWarning(`run=${run.id} ${warning.code}: ${warning.text}`)
    const { agentAt, turnEnded } = yield* apply(run, made.effects, now)
    yield* repo.saveOffset(run.id, end, agentAt === undefined ? undefined : { agent_at: agentAt })
    const after: After = { kept: { run: run.id, state: made.state, seq }, effects: made.effects, turnEnded }
    return after
  })

  const follow = Effect.fnUntraced(function* (run: Run, done: After) {
    common.setKept(run.task_id, done.kept)
    for (const effect of done.effects) {
      switch (effect._tag) {
        case "PreviewReset":
          yield* threads.endPreview(run.task_id)
          break
        case "PreviewText":
          yield* threads.preview(run.task_id, effect.text)
          break
        case "RateLimits": {
          const config = yield* common.configOf(run)
          if (config !== null) yield* usage.setLimits(config, rateLimits(effect.rateLimits), planType(effect.rateLimits))
          break
        }
        case "TokenUsage":
          yield* meter.onCodexUsage(run, effect.params)
          break
        case "Compacted":
          yield* meter.onCompacted(run, { trigger: effect.trigger })
          break
        case "SubagentEnded": {
          const status = ended(effect.status)
          if (status !== null) yield* waits.subagentEnded(run, effect.id, status, effect.summary)
          break
        }
        case "TurnEnded": {
          yield* meter.recordTurn(run, null)
          yield* turnHooks.turnEnded(run.task_id, { compact: run.kind === "compact" })
          if (effect.usageLimit) {
            const config = yield* common.configOf(run)
            if (config !== null) {
              yield* usage.codexRefused(config)
              yield* common.markLimitReset(run, config)
            }
          }
          break
        }
        case "ToolDone":
          yield* turnHooks.toolDone(run.task_id)
          break
        case "SessionStarted":
        case "TurnStarted":
        case "Echoed":
        case "Working":
        case "Notice":
        case "BoardToolsRefused":
          break
      }
    }
  })

  const skip = Effect.fnUntraced(function* (run: Run, problem: LineProblem, end: number) {
    if (problem._tag !== "Ignored") {
      yield* Effect.logWarning(`run=${run.id} skipping a line of its output: ${problem._tag}${"method" in problem ? ` ${yield* toJson(problem.method)}` : ""}`)
    }
    return yield* repo.saveOffset(run.id, end)
  })

  const handle = Effect.fnUntraced(function* (run: Run, raw: string, end: number) {
    const decoded = decodeLine(raw)
    if (Result.isFailure(decoded)) return yield* skip(run, decoded.failure, end)
    const line = decoded.success
    if (line._tag === "Request") {
      yield* repo.saveOffset(run.id, end)
      return yield* requests.handleCodex(run, line.request)
    }
    if (line._tag === "Resolved") {
      yield* repo.saveOffset(run.id, end)
      return yield* line.requestId === null ? Effect.void : Effect.flatMap(requestId(line.requestId), (id) => requests.cancel(run, id))
    }
    if (line._tag === "Model") return yield* repo.saveOffset(run.id, end)
    return yield* common.commitLine(
      run,
      db.tx(record(run, line, end)),
      (done) => follow(run, done),
      line._tag === "Notification" && (line.method === "turn/completed" || line.method === "thread/compacted"),
    )
  })

  const shape: RunOutputShape = {
    handle: (run, line, end) => common.guardLine(run, end, handle(run, line, end)).pipe(Effect.annotateLogs({ module: "runs" })),
    released: (run) => Effect.sync(() => common.releaseKept(run)),
  }
  return shape
})

export const CodexOutput = Layer.effect(
  RunOutput,
  Effect.gen(function* () {
    const claude = yield* RunOutput
    const codex = yield* makeCodexOutput
    const dir = yield* RunDir
    const codexRuns = MutableHashMap.empty<RunId, boolean>()
    const isCodex = Effect.fnUntraced(function* (run: Run) {
      const known = Option.getOrUndefined(MutableHashMap.get(codexRuns, run.id))
      if (known !== undefined) return known
      const found = (yield* dir.isCodex(run.id)) || (yield* dir.isAcp(run.id))
      MutableHashMap.set(codexRuns, run.id, found)
      return found
    })
    const handleChunk = claude.handleChunk
    return RunOutput.of({
      handle: (run, line, end) => Effect.flatMap(isCodex(run), (yes) => (yes ? codex.handle(run, line, end) : claude.handle(run, line, end))),
      ...(handleChunk === undefined
        ? {}
        : {
            handleChunk: (run, lines) =>
              Effect.flatMap(isCodex(run), (yes) =>
                yes ? Effect.forEach(lines, ([line, end]) => codex.handle(run, line, end), { concurrency: 1, discard: true }) : handleChunk(run, lines),
              ),
          }),
      released: (run) =>
        Effect.gen(function* () {
          MutableHashMap.remove(codexRuns, run.id)
          if (codex.released !== undefined) yield* codex.released(run)
          if (claude.released !== undefined) yield* claude.released(run)
        }),
    })
  }),
)
