import { Clock, DateTime, Effect, Layer, Schedule } from "effect"
import { Timestamp } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { LaunchFacts } from "./LaunchFacts.ts"
import { RunRepo } from "./RunRepo.ts"
import { Runs } from "./Runs.ts"

export const AUTO_COMPACT_AFTER_MINUTES = 50
export const AUTO_COMPACT_UNTIL_MINUTES = 60

const minutesAgo = (now: number, minutes: number) => Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(now - minutes * 60_000)))

export const compactIdle = Effect.gen(function* () {
  if ((yield* ServerConfig).noAgents) return
  const runs = yield* Runs
  const repo = yield* RunRepo
  const tasks = yield* TaskRepo
  const facts = yield* LaunchFacts
  const now = yield* Clock.currentTimeMillis
  for (const id of yield* repo.idleSessions(minutesAgo(now, AUTO_COMPACT_AFTER_MINUTES), minutesAgo(now, AUTO_COMPACT_UNTIL_MINUTES))) {
    const task = yield* tasks.get(id)
    if (task === null || ((yield* facts.config(task))?.agent ?? "claude") !== "claude") continue
    yield* runs
      .compact(id, `Compacting the conversation after ${AUTO_COMPACT_AFTER_MINUTES} minutes idle`)
      .pipe(Effect.catch((e) => Effect.logWarning(`task=${id} auto-compact failed: ${e._tag}`)))
  }
}).pipe(Effect.withSpan("Compaction.compactIdle"))

export const Compaction = Layer.effectDiscard(
  compactIdle.pipe(
    Effect.catchCause((cause) => Effect.logWarning("finding idle sessions failed", cause)),
    Effect.repeat(Schedule.spaced("60 seconds")),
    Effect.annotateLogs({ module: "runs" }),
    Effect.forkScoped,
  ),
)
