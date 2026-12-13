import { assert } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Layer, Option, Ref, Result, Stream } from "effect"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Project, Task } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { mcpLayer } from "../../../Main.ts"
import { nowTimestamp, toJson } from "../../../platform/columns.ts"
import { Db } from "../../../platform/Db.ts"
import { Events } from "../../../platform/Events.ts"
import type { ServerConfigShape } from "../../../platform/ServerConfig.ts"
import { ProjectRepo } from "../../../projects/ProjectRepo.ts"
import { RunOutput } from "../../../runs/RunOutput.ts"
import type { TaskColumns } from "../../../tasks/decide.ts"
import { TaskRepo } from "../../../tasks/TaskRepo.ts"
import { Wait } from "../../Wait.ts"
import { CommandApproval } from "../../wait/CommandApproval.ts"
import type { CommandAnswer, CommandInput } from "../../wait/CommandApproval.ts"
import { call, ok } from "./board.ts"

export const approvalOf = (asked: Ref.Ref<ReadonlyArray<CommandInput>>, answer: (input: CommandInput) => CommandAnswer = () => ({ allowed: true })) =>
  Layer.succeed(CommandApproval, CommandApproval.of({ ask: (_caller, input) => Ref.update(asked, (all) => [...all, input]).pipe(Effect.as(answer(input))) }))

export const WaitMcp = (approval: Layer.Layer<CommandApproval> = CommandApproval.layerNone) => mcpLayer(Wait.hooks).pipe(Layer.provideMerge(approval))
export const WaitBoard = (approval: Layer.Layer<CommandApproval> = CommandApproval.layerNone, overrides: Partial<ServerConfigShape> = {}) =>
  WaitMcp(approval).pipe(Layer.provideMerge(TestBoard(overrides)))
export const ServerAgain = (approval: Layer.Layer<CommandApproval> = CommandApproval.layerNone) =>
  WaitMcp(approval).pipe(Layer.provideMerge(Layer.fresh(Wait.layer)))

export const waitingOn = (id: string) =>
  Effect.map(
    Effect.flatMap(Events, (events) => events.watch(undefined)),
    (watching): Effect.Effect<Task> =>
      watching.live.pipe(
        Stream.filterMap((e) => (e.type === "task" && e.task.id === id && e.task.agent_wait !== null ? Result.succeed(e.task) : Result.failVoid)),
        Stream.runHead,
        Effect.map(Option.getOrElse(() => assert.fail("the events ended before the task showed a wait"))),
      ),
  )

export const change = (id: string, columns: TaskColumns) =>
  Effect.gen(function* () {
    const [repo, events] = [yield* TaskRepo, yield* Events]
    yield* (yield* Db).tx(
      Effect.gen(function* () {
        yield* repo.write(TaskId.make(id), columns, yield* nowTimestamp)
        const after = yield* repo.get(id)
        if (after !== null) yield* events.emit({ type: "task", task: after })
      }),
    )
  })

export const reload = (id: string) => Effect.flatMap(TaskRepo, (repo) => Effect.map(repo.get(id), (t) => t ?? assert.fail(`task ${id} is gone`)))

export const repoOf = (p: Project) =>
  Effect.gen(function* () {
    const path = Option.getOrElse(yield* (yield* ProjectRepo).get(p.id), () => assert.fail("no project")).repo_path
    yield* (yield* FileSystem.FileSystem).makeDirectory(path, { recursive: true }).pipe(Effect.orDie)
    return path
  })

export const review = (thread: string, state: "running" | "passed" | "issues" | "failed" | "stopped", at: string) => ({
  thread_id: TaskId.make(thread),
  state,
  head: null,
  summary: "A long summary. ".repeat(200),
  issues: state === "issues" ? ["an issue"] : [],
  fixes: 0,
  extra_rounds: 0,
  updated_at: Timestamp.make(at),
  reviewers: [],
})

export const feed = (agent: FakeAgent, line: unknown, end: number) =>
  Effect.flatMap(toJson(line), (json) => Effect.flatMap(RunOutput, (out) => out.handle(agent.run, json, end)))

export const waitThen = <E, R>(agent: FakeAgent, id: string, args: unknown, then: (shown: Task) => Effect.Effect<unknown, E, R>, callId?: string) =>
  Effect.gen(function* () {
    const waiting = yield* waitingOn(id)
    const f = yield* Effect.forkChild(call(agent, "wait", args, callId))
    yield* then(yield* waiting)
    return yield* Fiber.join(f)
  })

export const waitOk = <E, R>(agent: FakeAgent, id: string, args: unknown, then: (shown: Task) => Effect.Effect<unknown, E, R>, callId?: string) =>
  Effect.map(waitThen(agent, id, args, then, callId), ok)
