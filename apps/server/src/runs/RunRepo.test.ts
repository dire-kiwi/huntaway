import { assert, describe } from "@effect/vitest"
import { Effect, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import { fakeTask } from "@huntaway/testing"
import { RunId } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import type { RunKind } from "./Run.ts"
import { RunRepo } from "./RunRepo.ts"
import { AT, runsTest } from "./tests/helpers.ts"

const newRun = (task: TaskId, kind: RunKind = "prompt") =>
  Effect.gen(function* () {
    const [repo, random] = [yield* RunRepo, yield* SecureRandom.SecureRandom]
    return yield* repo.insert({ id: RunId.make(yield* random.uuidV4()), task_id: task, kind, created_at: AT })
  })

describe("RunRepo", () => {
  runsTest("a run is inserted preparing, and the latest and later runs go by the order they started", function* () {
    const [repo, task] = [yield* RunRepo, yield* fakeTask]
    const first = yield* newRun(task)
    assert.deepStrictEqual([first.phase, first.out_offset, first.stop, first.between_turns, first.cost_usd], ["preparing", 0, "none", false, 0])
    assert.isTrue(first.isLive && first.acceptsInput)
    const compact = yield* newRun(task, "compact")
    assert.deepStrictEqual([compact.acceptsInput, yield* repo.laterThan(first), yield* repo.laterThan(compact)], [false, true, false])
    assert.deepStrictEqual([Option.getOrThrow(yield* repo.latest(task)).id, Option.getOrThrow(yield* repo.latest(task, "prompt")).id], [compact.id, first.id])
    assert.deepStrictEqual(
      (yield* repo.active).map((r) => r.id),
      [first.id, compact.id],
    )
    yield* repo.setPhase(first.id, "running")
    assert.deepStrictEqual([yield* repo.end(first.id, AT), yield* repo.end(first.id, AT)], [true, false])
    const ended = Option.getOrThrow(yield* repo.get(first.id))
    assert.deepStrictEqual([ended.phase, ended.ended_at, ended.isLive], ["exited", AT, false])
    assert.deepStrictEqual(
      (yield* repo.active).map((r) => r.id),
      [compact.id],
    )
    assert.isTrue(yield* repo.hasActive(task))
    yield* repo.end(compact.id, AT)
    assert.isFalse(yield* repo.hasActive(task))
  })

  runsTest("saves the offset and the progress columns", function* () {
    const [repo, r] = [yield* RunRepo, yield* newRun(yield* fakeTask)]
    assert.strictEqual(yield* repo.saveOffset(r.id, 1234), 1234)
    yield* repo.update(r.id, { between_turns: true, saw_result: true, result_error: "boom", stop: "requested", stop_id: "stop-1", turn_tokens: 99 })
    const row = Option.getOrThrow(yield* repo.get(r.id))
    assert.deepStrictEqual(
      [row.out_offset, row.between_turns, row.saw_result, row.result_error, row.stop, row.stop_id, row.turn_tokens, row.finished],
      [1234, true, true, "boom", "requested", "stop-1", 99, false],
    )
  })

  runsTest("a session's folder is its first run's", function* () {
    const [repo, task] = [yield* RunRepo, yield* fakeTask]
    yield* repo.update((yield* newRun(task)).id, { config_dir: "/a", session_id: "s1", board_tools: true, code_mode: true })
    yield* repo.update((yield* newRun(task)).id, { config_dir: "/b", session_id: "s1" })
    yield* repo.update((yield* newRun(task)).id, { config_dir: "", session_id: "s2" })
    assert.deepStrictEqual(
      [yield* repo.sessionConfigDir(task, "s1"), yield* repo.sessionConfigDir(task, "s2"), yield* repo.sessionConfigDir(task, "s3")],
      [Option.some("/a"), Option.some(""), Option.none()],
    )
    assert.deepStrictEqual([yield* repo.sessionBoardTools(task, "s1"), yield* repo.sessionBoardTools(task, "s2")], [true, false])
    assert.deepStrictEqual(
      [yield* repo.sessionCodeMode(task, "s1"), yield* repo.sessionCodeMode(task, "s2"), yield* repo.sessionCodeMode(task, "s3")],
      [true, false, false],
    )
  })

  runsTest("a run that resumes a session is charged only what it adds", function* () {
    const [repo, task] = [yield* RunRepo, yield* fakeTask]
    const cost = (r: RunId) => repo.get(r).pipe(Effect.map((row) => Option.getOrThrow(row).cost_usd))
    const charged = (r: RunId, session: string | null, total: number, counted = true) => repo.addCost(r, session, total, counted)

    const first = yield* newRun(task)
    assert.closeTo(yield* charged(first.id, "s1", 1.0), 1.0, 1e-9)
    assert.closeTo(yield* charged(first.id, "s1", 1.5), 0.5, 1e-9)
    assert.closeTo(yield* cost(first.id), 1.5, 1e-9)
    assert.closeTo(yield* charged((yield* newRun(task, "compact")).id, "s1", 1.75), 0.25, 1e-9)
    const again = yield* newRun(task)
    yield* charged(again.id, "s1", 2.0)
    yield* charged(again.id, "s1", 2.5)
    assert.closeTo(yield* cost(again.id), 0.75, 1e-9)
    const failed = yield* newRun(task)
    assert.deepStrictEqual([yield* charged(failed.id, "s1", 0, false), yield* cost(failed.id)], [0, 0])
    assert.closeTo(yield* charged((yield* newRun(task)).id, "s1", 2.75), 0.25, 1e-9)

    yield* repo.update((yield* newRun(task)).id, { session_id: "s2" })
    assert.closeTo(yield* charged((yield* newRun(task)).id, "s2", 3.0), 3.0, 1e-9)
    const lower = yield* newRun(task)
    assert.closeTo(yield* charged(lower.id, "s2", 0.5), 0.5, 1e-9)
    assert.closeTo(yield* charged(lower.id, "s2", 0.75), 0.25, 1e-9)
    assert.closeTo(yield* cost(lower.id), 0.75, 1e-9)
    assert.closeTo(yield* charged((yield* newRun(task)).id, "s2", 1.2), 0.45, 1e-9)
    const unnamed = yield* newRun(task)
    assert.closeTo(yield* charged(unnamed.id, null, 0.3), 0.3, 1e-9)
    assert.closeTo(yield* charged(unnamed.id, null, 0.4), 0.1, 1e-9)
    assert.strictEqual(Option.getOrThrow(yield* repo.get(unnamed.id)).session_cost, 0.4)
  })
})
