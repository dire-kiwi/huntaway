import { Context, DateTime, Effect, Layer, Option, Schema } from "effect"
import { Invalid, SUGGESTIONS_CODE, TaskId, TaskSuggestions } from "@huntaway/contracts"
import type { Status, SuggestionChoice, SuggestionOutcome, TaskPatch, TaskSuggestion } from "@huntaway/contracts"
import type { Actor } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { UserMessages } from "../permissions/UserMessages.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { reminderTime } from "../tasks/reminders.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import { cardText, refusal, settled } from "./suggestionText.ts"

export class SuggestionNotFound extends Schema.TaggedError<SuggestionNotFound, { readonly brand: unique symbol }>()("SuggestionNotFound", {
  task_id: Schema.String,
  item_id: Schema.String,
  index: Schema.Finite,
}) {}

export class SuggestionClosed extends Schema.TaggedError<SuggestionClosed, { readonly brand: unique symbol }>()("SuggestionClosed", {
  detail: Schema.String,
}) {}

const MOVES = {
  done: { status: "done", resolution: "done" },
  wont_fix: { status: "done", resolution: "wont_fix" },
  merge: { status: "ready_for_merge" },
  backlog: { status: "backlog" },
} as const satisfies Readonly<Record<string, TaskPatch & { readonly status: Status }>>

export interface ActOptions {
  readonly by: Actor
  readonly beforeMove?: ((task: TaskId, status: Status) => Effect.Effect<void>) | undefined
  readonly todosOverride?: boolean | undefined
}

const decodeCard = Schema.decodeUnknownOption(TaskSuggestions)

export class Suggestions extends Context.Service<Suggestions>()("huntaway-server/assistant/Suggestions", {
  make: Effect.gen(function* () {
    const threads = yield* Threads
    const store = yield* ThreadStore
    const tasks = yield* Tasks
    const userMessages = yield* UserMessages
    const deletion = yield* TaskDeletion
    const locks = yield* KeyedLock

    const post = Effect.fn("Suggestions.post")(function* (thread: TaskId, card: TaskSuggestions) {
      return yield* threads.card(thread, SUGGESTIONS_CODE, cardText(card), card)
    })

    const cardOf = Effect.fnUntraced(function* (thread: TaskId, item: string, index: number) {
      const it = (yield* store.item(thread, item))?.item
      const card = it?.type === "notice" && it.code === SUGGESTIONS_CODE ? decodeCard(it.metadata) : Option.none()
      return Option.isSome(card) ? card.value : yield* new SuggestionNotFound({ task_id: thread, item_id: item, index })
    })

    const apply = Effect.fnUntraced(function* (
      row: TaskSuggestion,
      choice: SuggestionChoice,
      { by, beforeMove = () => Effect.void, todosOverride }: ActOptions,
    ) {
      const id = TaskId.make(row.task_id)
      const outcome: SuggestionOutcome = { choice, at: yield* nowTimestamp }
      switch (choice) {
        case "done":
        case "wont_fix":
        case "merge":
        case "backlog": {
          const move = MOVES[choice]
          yield* beforeMove(id, move.status)
          yield* tasks.update(id, todosOverride === true ? { ...move, todos_override: true } : move, by)
          return outcome
        }
        case "remind": {
          const when = reminderTime(row.remind_at ?? "", yield* DateTime.now, DateTime.zoneMakeLocal())
          if (when === null || when === "") return yield* new Invalid({ field: "remind_at", reason: `can't read the reminder's time "${row.remind_at ?? ""}"` })
          yield* tasks.update(id, { remind_at: when, reminder: row.reason }, by)
          return { ...outcome, remind_at: when }
        }
        case "start":
          yield* userMessages.send(id, "")
          return outcome
        case "message":
          yield* userMessages.send(id, row.message ?? "")
          return outcome
        case "delete":
          yield* deletion.delete(id, { deleteBranch: false }, by)
          return outcome
        case "keep":
          break
      }
      return outcome
    })

    const act = Effect.fn("Suggestions.act")(function* (thread: TaskId, item: string, index: number, choice: SuggestionChoice, options: ActOptions) {
      yield* locks.withLock(["suggestions", thread])(
        Effect.gen(function* () {
          const card = yield* cardOf(thread, item, index)
          const row = card.suggestions[index]
          if (row === undefined) return yield* new SuggestionNotFound({ task_id: thread, item_id: item, index })
          const refused = refusal(row, choice)
          if (refused !== null)
            return yield* refused.closed ? new SuggestionClosed({ detail: refused.reason }) : new Invalid({ field: "choice", reason: refused.reason })
          const outcome = yield* apply(row, choice, options)
          return yield* threads.updateItem(thread, item, { metadata: settled(card, index, outcome) })
        }),
      )
    })

    return { post, act }
  }),
}) {
  static readonly layer = Layer.effect(Suggestions, Suggestions.make)
}
