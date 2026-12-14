import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Option, Queue } from "effect"
import { fakeAgent, TestRuns, whileTicking } from "@huntaway/testing"
import { Changes } from "../platform/Changes.ts"
import { RunDir } from "./RunDir.ts"
import { FOLDER_REMOVED, RunFollower, SHIM_VANISHED } from "./RunFollower.ts"
import { RunOutput } from "./RunOutput.ts"
import { RunRepo } from "./RunRepo.ts"
import { Shim } from "./Shim.ts"
import { linesTest, OK, runExited } from "./tests/helpers.ts"

const text = (line: string) => `{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"${line}"}]}}`
const takeLines = (lines: Queue.Queue<string>, n: number) =>
  whileTicking(Effect.forEach(Array.from({ length: n }), () => Queue.take(lines), { concurrency: 1 }))
const exited = Effect.flatMap(Changes, (c) => whileTicking(c.take))
const followWorking = (lines: Queue.Queue<string>) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent({ output: `${text("working")}\n` })
    yield* (yield* RunFollower).follow(agent.run)
    assert.deepStrictEqual(yield* takeLines(lines, 1), [text("working")])
    return agent
  })

describe("RunFollower", () => {
  linesTest("hands on each line in order, saves the offset, and tells of the exit once everything is read", function* (lines) {
    const [follower, repo, fs, agent] = [yield* RunFollower, yield* RunRepo, yield* FileSystem.FileSystem, yield* fakeAgent()]
    yield* agent.write([text("one"), text("two")])
    yield* follower.follow(agent.run)
    assert.isTrue(yield* follower.isFollowing(agent.run.id))
    assert.deepStrictEqual(yield* takeLines(lines, 2), [text("one"), text("two")])
    yield* agent.write([text("three")])
    assert.deepStrictEqual(yield* takeLines(lines, 1), [text("three")])
    yield* agent.write([text("four")])
    yield* agent.end(OK)
    const change = runExited(yield* exited)
    assert.deepStrictEqual([change.run, change.task, change.exit, change.errorTail], [agent.run.id, agent.run.task_id, OK, ""])
    assert.deepStrictEqual(yield* Queue.takeAll(lines), [text("four")])
    assert.strictEqual(Option.getOrThrow(yield* repo.get(agent.run.id)).out_offset, Number((yield* fs.stat(`${agent.dir}/out.jsonl`)).size))
    assert.isFalse(yield* follower.isFollowing(agent.run.id))
  })

  linesTest("a restarted server goes on from the saved offset", function* (lines) {
    const before = `${text("one")}\n${text("two")}\n`
    const agent = yield* fakeAgent({ output: `${before}${text("three")}\n`, offset: Buffer.byteLength(before) })
    yield* agent.end()
    yield* (yield* RunFollower).follow(agent.run)
    runExited(yield* exited)
    assert.deepStrictEqual(yield* Queue.takeAll(lines), [text("three")])
  })

  linesTest("takes in the last line of an exited run whole, and quotes the end of err.log", function* (lines) {
    const agent = yield* fakeAgent({ output: `${text("one")}\n${text("cut")}` })
    yield* (yield* FileSystem.FileSystem).writeFileString(`${agent.dir}/err.log`, "it broke\n")
    yield* agent.end({ code: 1, signal: null })
    yield* (yield* RunFollower).follow(agent.run)
    const change = runExited(yield* exited)
    assert.deepStrictEqual([change.exit, change.errorTail, yield* Queue.takeAll(lines)], [{ code: 1, signal: null }, "it broke\n", [text("one"), text("cut")]])
  })

  linesTest("ends a run whose shim vanished without writing its exit", function* (lines) {
    const [follower, dir, agent] = [yield* RunFollower, yield* RunDir, yield* fakeAgent({ output: `${text("working")}\n` })]
    yield* agent.shimGone
    yield* follower.follow(agent.run)
    const expected = { code: null, signal: null, error: SHIM_VANISHED }
    assert.deepStrictEqual([runExited(yield* exited).exit, yield* dir.exit(agent.run.id), yield* Queue.takeAll(lines)], [expected, expected, [text("working")]])
  })

  linesTest("ends a run whose folder was removed", function* (lines) {
    const agent = yield* followWorking(lines)
    yield* (yield* RunDir).remove(agent.run.id)
    const change = runExited(yield* exited)
    assert.deepStrictEqual([change.exit, change.errorTail], [{ code: null, signal: null, error: FOLDER_REMOVED }, ""])
  })

  linesTest("stopping the follower leaves the agent alone", function* (lines) {
    const [follower, dir, agent] = [yield* RunFollower, yield* RunDir, yield* followWorking(lines)]
    yield* follower.stop(agent.run.id)
    assert.deepStrictEqual([yield* follower.isFollowing(agent.run.id), yield* dir.exit(agent.run.id), yield* agent.inputClosed], [false, null, false])
  })

  it.effect("tells the line handler when it lets a run go: the run exited, or following it was stopped", () =>
    Effect.gen(function* () {
      const [lines, released] = [yield* Queue.unbounded<string>(), yield* Queue.unbounded<string>()]
      const output = Layer.succeed(
        RunOutput,
        RunOutput.of({
          handle: (_, line) => Queue.offer(lines, line).pipe(Effect.asVoid),
          released: (run) => Queue.offer(released, run.id).pipe(Effect.asVoid),
        }),
      )
      yield* Effect.gen(function* () {
        const ending = yield* followWorking(lines)
        yield* ending.end(OK)
        runExited(yield* exited)
        assert.strictEqual(yield* whileTicking(Queue.take(released)), ending.run.id)
        const stopped = yield* followWorking(lines)
        yield* (yield* RunFollower).stop(stopped.run.id)
        assert.strictEqual(yield* Queue.take(released), stopped.run.id)
      }).pipe(Effect.provide(TestRuns(output)))
    }).pipe(Effect.scoped),
  )

  linesTest("tells a vanished shim from a live one", function* () {
    const [shim, fs, agent] = [yield* Shim, yield* FileSystem.FileSystem, yield* fakeAgent()]
    assert.isFalse(yield* shim.vanished(agent.run.id))
    yield* fs.writeFileString(`${agent.dir}/shim.pid`, String(process.pid))
    assert.isFalse(yield* shim.vanished(agent.run.id))
    yield* fs.writeFileString(`${agent.dir}/run.json`, '{"boot":"a boot before this one","format":6}')
    assert.strictEqual(yield* shim.vanished(agent.run.id), (yield* RunDir).boot !== null)
    yield* agent.shimGone
    assert.isTrue(yield* shim.vanished(agent.run.id))
    yield* agent.end()
    assert.isFalse(yield* shim.vanished(agent.run.id))
  })
})
