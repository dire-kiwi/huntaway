import { Context, Effect, FiberSet, Layer, Ref, Result, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { Task, TaskId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { titleFromDescription, titleInput, titleRefresh } from "../prompts/titles.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { SideCalls } from "./SideCalls.ts"
import { taskAgentConfig, TitleModel } from "./TitleModel.ts"
import { beginRefresh, clean, endRefresh, isKeep, MESSAGES, newTitle, noRefreshes, refreshInput } from "./titles/text.ts"
import type { Refreshes } from "./titles/text.ts"

export class TitleFailed extends Schema.TaggedError<TitleFailed, { readonly brand: unique symbol }>()("TitleFailed", { reason: Schema.String }) {}

export class Titles extends Context.Service<Titles>()("huntaway-server/agents/Titles", {
  make: Effect.gen(function* () {
    const tasks = yield* Tasks
    const repo = yield* TaskRepo
    const configs = yield* AgentConfigRepo
    const readers = yield* ThreadReaders
    const model = yield* TitleModel
    const sideCalls = yield* SideCalls
    const db = yield* Db
    const sql = yield* SqlClient.SqlClient
    const refreshes = yield* Ref.make<Refreshes>(noRefreshes)
    const background = yield* FiberSet.make()

    const ask = Effect.fnUntraced(function* (task: Task, system: string, input: string) {
      const config = yield* taskAgentConfig(configs, repo, task)
      const answer = yield* model.ask(config, system, input)
      if (answer.spent !== null) yield* sideCalls.record("title", task.id, config?.id ?? null, answer.spent)
      if (Result.isFailure(answer.reply)) return yield* new TitleFailed({ reason: answer.reply.failure })
      const title = clean(answer.reply.success)
      if (title === "") return yield* new TitleFailed({ reason: `${config?.agent ?? "claude"} returned no title` })
      return title
    })

    const save = (id: TaskId, old: string | null, title: string) =>
      tasks
        .change(id, (t) => (t.title_pinned || (old !== null && t.title !== old) || t.title === title ? null : { title }), Actor.board)
        .pipe(
          Effect.asVoid,
          Effect.catchTag("TaskNotFound", () => Effect.void),
        )

    const generate = Effect.fn("Titles.generate")(function* (id: TaskId) {
      const task = yield* repo.get(id)
      if (task === null) return
      const title = yield* ask(task, titleFromDescription, titleInput(task.description)).pipe(
        Effect.catchTag("TitleFailed", (e) => Effect.as(Effect.logWarning(`task ${id}: title generation failed: ${e.reason}`), null)),
      )
      if (title !== null) yield* save(id, task.title, title)
    })

    const queuedUserText = (id: TaskId) =>
      sql<{ readonly text: string }>`SELECT text FROM task_queue WHERE task_id = ${id} AND source = 'user' ORDER BY seq`.pipe(
        Effect.map((rows) => (rows.length === 0 ? null : rows.map((r) => r.text).join("\n\n"))),
        Effect.orDie,
      )

    const reconsider = Effect.fnUntraced(function* (id: TaskId) {
      const read = yield* db.tx(
        Effect.gen(function* () {
          const task = yield* repo.get(id)
          if (task === null || task.kind !== "task" || task.title_pinned) return null
          return { task, replies: yield* readers.userReplies(id, MESSAGES), queued: yield* queuedUserText(id) }
        }),
      )
      if (read === null) return null
      const { task, replies, queued } = read
      if (task.description.trim() === "" && replies.replies.length === 0 && !task.steering.some((s) => !s.from_agent) && queued === null) return null
      const input = refreshInput(
        { title: task.title, description: task.description, steering: task.steering, queued_user_text: queued },
        replies.replies,
        replies.since,
        replies.earlier,
      )
      let reply = yield* ask(task, titleRefresh, input)
      if (newTitle(reply, task.title) === null && !isKeep(reply, task.title)) reply = yield* ask(task, titleRefresh, input)
      const title = newTitle(reply, task.title)
      return title === null || title === task.title ? null : title
    })

    const refreshNumbered = (id: TaskId, n: number) =>
      Effect.gen(function* () {
        const found = yield* Effect.result(reconsider(id))
        const latest = yield* Ref.modify(refreshes, (s) => endRefresh(s, id, n))
        if (Result.isFailure(found)) {
          yield* Effect.logWarning(`task ${id}: title refresh failed: ${found.failure.reason}`)
          return
        }
        if (found.success !== null && latest) yield* save(id, null, found.success)
      })

    const begin = (id: TaskId) => Ref.modify(refreshes, (s) => beginRefresh(s, id))

    return {
      generate,
      generateLater: Effect.fn("Titles.generateLater")(function* (id: TaskId, then: Effect.Effect<void> = Effect.void) {
        yield* FiberSet.run(background, generate(id).pipe(Effect.andThen(then)))
      }),
      refresh: Effect.fn("Titles.refresh")(function* (id: TaskId) {
        yield* refreshNumbered(id, yield* begin(id))
      }),
      refreshLater: Effect.fn("Titles.refreshLater")(function* (id: TaskId) {
        const n = yield* begin(id)
        yield* FiberSet.run(background, refreshNumbered(id, n).pipe(Effect.withSpan("Titles.refresh")))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
