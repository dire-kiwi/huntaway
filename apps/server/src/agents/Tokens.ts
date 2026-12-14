import { Context, DateTime, Effect, FiberSet, FileSystem, Layer, Option, Schema, Semaphore, Stream } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { elapsedMs, Telemetry } from "../platform/Telemetry.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { expandHome, isRecord, parseJson } from "./adapterSupport.ts"
import { savedFor, TokenRepo } from "./TokenRepo.ts"
import type { PendingRun, Saved } from "./TokenRepo.ts"
import { claudeCounter, claudeLineCounts, codexLineCounts, countAcp, countClaude, countCodex, counted, rolloutModel, startedThread } from "./tokens/count.ts"
import type { Before, Counted, Earlier } from "./tokens/count.ts"
import { counts, countsFromJson, scale } from "./tokens/counts.ts"
import type { ByModel } from "./tokens/counts.ts"

const byModel = (text: string): ByModel | null => {
  const v = parseJson(text)
  if (!isRecord(v)) return null
  const out: ByModel = {}
  for (const [m, c] of Object.entries(v)) out[m] = countsFromJson(c)
  return out
}

export const beforeOf = (saved: Saved): Before | null => {
  const totals = byModel(saved.usage_snapshot)
  return totals === null ? null : { totals, tail: (saved.usage_tail === null ? null : byModel(saved.usage_tail)) ?? {} }
}

const pad = (n: number) => String(n).padStart(2, "0")
const CodexSpec = Schema.fromJsonString(Schema.Struct({ model: Schema.optional(Schema.Unknown), thread_id: Schema.optional(Schema.Unknown) }))
const AcpSpecFile = Schema.fromJsonString(Schema.Struct({ model: Schema.optional(Schema.Unknown) }))
const ExitFile = Schema.fromJsonString(
  Schema.Struct({ code: Schema.optional(Schema.Unknown), signal: Schema.optional(Schema.Unknown), error: Schema.optional(Schema.Unknown) }),
)
const LaunchSpec = Schema.fromJsonString(Schema.Struct({ config_dir: Schema.optional(Schema.Unknown) }))

export class Tokens extends Context.Service<Tokens>()("huntaway-server/agents/Tokens", {
  make: Effect.gen(function* () {
    const repo = yield* TokenRepo
    const tasks = yield* TaskRepo
    const telemetry = yield* Telemetry
    const db = yield* Db
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const config = yield* ServerConfig
    const one = yield* Semaphore.make(1)
    const background = yield* FiberSet.make()

    const now = Effect.map(DateTime.now, (t) => Timestamp.make(DateTime.formatIso(t)))
    const exists = (path: string) => fs.exists(path).pipe(Effect.orElseSucceed(() => false))

    const linesOf = (path: string, keep: (line: string) => boolean) =>
      fs.stream(path).pipe(
        Stream.decodeText(),
        Stream.splitLines,
        Stream.filter(keep),
        Stream.runCollect,
        Effect.orElseSucceed((): ReadonlyArray<string> => []),
      )

    const claudeCount = (path: string, earlier: Earlier) =>
      Effect.suspend(() => {
        const counter = claudeCounter(earlier)
        return fs.stream(path).pipe(
          Stream.decodeText(),
          Stream.splitLines,
          Stream.filter(claudeLineCounts),
          Stream.runForEach((line) => Effect.sync(() => counter.line(line))),
          Effect.map(() => counter.done()),
          Effect.orElseSucceed(() => countClaude([], earlier)),
        )
      })

    const readJson = <A>(path: string, schema: Schema.Codec<A, string>) =>
      fs.readFileString(path).pipe(
        Effect.flatMap(Schema.decodeEffect(schema)),
        Effect.asSome,
        Effect.orElseSucceed(() => Option.none<A>()),
      )

    const rolloutModelOf = Effect.fnUntraced(function* (configDir: string, thread: string, at: Timestamp) {
      const start = DateTime.make(at)
      if (Option.isNone(start)) return null
      const suffix = `-${thread}.jsonl`
      for (const days of [0, -1, 1]) {
        const day = DateTime.toParts(DateTime.setZone(DateTime.add(start.value, { days }), DateTime.zoneMakeLocal()))
        const folder = `${configDir}/sessions/${day.year}/${pad(day.month)}/${pad(day.day)}`
        const names = yield* fs.readDirectory(folder).pipe(Effect.orElseSucceed((): ReadonlyArray<string> | null => null))
        const file = names?.find((n) => `${folder}/${n}`.endsWith(suffix))
        if (file !== undefined) return rolloutModel(yield* linesOf(`${folder}/${file}`, (l) => l.includes('"turn_context"')))
      }
      return null
    })

    const codexModel = Effect.fnUntraced(function* (run: PendingRun, dir: string) {
      const spec = Option.getOrUndefined(yield* readJson(`${dir}/codex.json`, CodexSpec))
      if (typeof spec?.model === "string" && spec.model !== "") return spec.model
      const launch = Option.getOrUndefined(yield* readJson(`${dir}/spec.json`, LaunchSpec))
      const thread =
        typeof spec?.thread_id === "string" ? spec.thread_id : startedThread(yield* linesOf(`${dir}/out.jsonl`, (l) => l.includes("thread/started")))
      const configDir = typeof launch?.config_dir === "string" ? launch.config_dir : "~/.codex"
      if (thread !== null) {
        const m = yield* rolloutModelOf(expandHome(configDir, config.home), thread, run.created_at)
        if (m !== null) return m
      }
      return (yield* tasks.get(run.task_id))?.model ?? "codex"
    })

    const acpModel = Effect.fnUntraced(function* (run: PendingRun, dir: string) {
      const specModel = Option.getOrUndefined(yield* readJson(`${dir}/acp.json`, AcpSpecFile))?.model
      return typeof specModel === "string" && specModel !== "" ? specModel : ((yield* tasks.get(run.task_id))?.model ?? "acp")
    })

    const estimate = Effect.fnUntraced(function* (run: PendingRun) {
      const out = counted("claude")
      out.estimated = true
      const task = yield* tasks.get(run.task_id)
      let configId = task?.claude_config_id ?? null
      if (task !== null && configId === null && task.session_id === null) {
        const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
        configId = (yield* tasks.configs(task.profile_id, project))[0] ?? null
      }
      const agent = configId === null ? null : yield* repo.configAgent(configId)
      if (agent === "codex" || agent === "acp") out.runtime = agent
      if (run.cost_usd > 0) out.models[(yield* repo.runModel(run.id)) ?? task?.model ?? "unknown"] = counts({ cost: run.cost_usd })
      return out
    })

    const report = (run: PendingRun, c: Counted, dir: string) =>
      Effect.gen(function* () {
        if (!(yield* telemetry.on)) return
        const r = yield* repo.runFacts(run.id)
        if (r === null) return
        const ts = r.ended_at ?? (yield* now)
        const claude = c.runtime === "claude"
        let cost = 0
        let main: readonly [string, number] | null = null
        for (const [model, n] of Object.entries(c.models)) {
          cost += claude ? n.cost : 0
          if (main === null || n.output > main[1]) main = [model, n.output]
          yield* telemetry.runEvent(run.id, {
            ts,
            event: "run_usage",
            kind: r.kind,
            runtime: c.runtime,
            model,
            session_id: c.session ?? "",
            input_tokens: n.input,
            output_tokens: n.output,
            cache_read_tokens: n.cache_read,
            cache_write_tokens: n.cache_write,
            reasoning_tokens: n.reasoning,
            cost_usd: claude ? n.cost : 0,
            estimated: c.estimated,
          })
        }
        const exit = Option.getOrUndefined(yield* readJson(`${dir}/exit`, ExitFile))
        yield* telemetry.runEvent(run.id, {
          ts,
          event: "run_end",
          kind: r.kind,
          runtime: c.runtime,
          model: main?.[0] ?? "",
          session_id: c.session ?? "",
          status: r.result_error !== null ? "error" : r.saw_result !== 0 ? "success" : "no_result",
          outcome: r.attention ?? "",
          exit_code: typeof exit?.code === "number" ? exit.code : -1,
          duration_ms: elapsedMs(r.created_at, ts),
          cost_usd: cost,
          estimated: c.estimated,
          error: r.result_error ?? (typeof exit?.error === "string" ? exit.error : ""),
          attrs: { signal: typeof exit?.signal === "number" ? exit.signal : "", stopped: r.stop, finished: r.finished },
        })
      }).pipe(Effect.ignoreCause)

    const countRun = Effect.fnUntraced(function* (run: PendingRun) {
      const dir = dataDir.runDir(run.id)
      const outFile = `${dir}/out.jsonl`
      const saved = yield* repo.savedBefore(run.task_id, run.seq)
      const earlier: Earlier = (key) => {
        const row = savedFor(saved, key)
        return row === null ? null : beforeOf(row)
      }
      let result: Counted
      if (!(yield* exists(outFile))) result = yield* estimate(run)
      else if (yield* exists(`${dir}/codex.json`)) result = countCodex(yield* linesOf(outFile, codexLineCounts), yield* codexModel(run, dir), earlier)
      else if (yield* exists(`${dir}/acp.json`)) result = countAcp(yield* linesOf(outFile, codexLineCounts), yield* acpModel(run, dir))
      else {
        result = yield* claudeCount(outFile, earlier)
        const cost = Object.values(result.models).reduce((s, c) => s + c.cost, 0)
        if (run.cost_usd > 0 && cost > run.cost_usd * 1.05 + 0.01) {
          const f = run.cost_usd / cost
          for (const c of Object.values(result.models)) scale(c, f)
          result.estimated = true
        }
      }
      if (yield* db.tx(repo.save(run.id, result, yield* now))) yield* report(run, result, dir)
    })

    const countPending = Effect.fn("Tokens.countPending")(function* (task: TaskId | null) {
      return yield* Semaphore.withPermits(
        one,
        1,
      )(
        Effect.gen(function* () {
          const runs = yield* repo.pending(task)
          for (const run of runs) {
            yield* countRun(run).pipe(
              Effect.catchCause((cause) =>
                Effect.logWarning(`tokens: run=${run.id} counting the run's tokens`, cause).pipe(
                  Effect.andThen(Effect.flatMap(now, (at) => repo.markCounted(run.id, at))),
                ),
              ),
            )
          }
          return runs.length
        }),
      )
    })

    return {
      countPending,
      runEnded: Effect.fn("Tokens.runEnded")(function* (task: TaskId) {
        yield* FiberSet.run(background, countPending(task).pipe(Effect.catchCause((cause) => Effect.logWarning(`tokens: task=${task} counting tokens`, cause))))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
