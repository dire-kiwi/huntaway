import { Context, Effect, Layer } from "effect"
import type { Timestamp } from "@huntaway/contracts"
import { Telemetry } from "../platform/Telemetry.ts"
import { minorNoted } from "./model.ts"
import { ReviewRepo } from "./ReviewRepo.ts"
import type { StatRow } from "./ReviewRepo.ts"

export type Submission = Omit<StatRow, "minor_noted"> & { readonly summary: string | null }

export class ReviewStats extends Context.Service<ReviewStats>()("huntaway-server/review/ReviewStats", {
  make: Effect.gen(function* () {
    const repo = yield* ReviewRepo
    const telemetry = yield* Telemetry
    return {
      record: Effect.fn("ReviewStats.record")(function* (s: Submission, at: Timestamp) {
        const { summary, ...row } = s
        const effort = yield* repo.addStat({ ...row, minor_noted: minorNoted(s.minor, summary) }, at)
        yield* telemetry.taskEvent(s.task_id, {
          ts: at,
          event: "review",
          run_id: s.run_id,
          status: s.verdict,
          effort: effort ?? "",
          attrs: { round: s.round, serious: s.serious, minor: s.minor ?? "", reviewer: s.label ?? "", thread_id: s.thread_id },
        })
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(ReviewStats, ReviewStats.make)
}
