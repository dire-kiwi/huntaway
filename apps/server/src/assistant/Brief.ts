import { Context, DateTime, Effect, Layer, Result } from "effect"
import { Invalid, NotFound } from "@huntaway/contracts"
import type { BriefFeedback, BriefRating, Conflict, NewAutomation, ProfileId, Task, TaskDocument, TaskId, Unavailable, Weekday } from "@huntaway/contracts"
import { Automations } from "../automations/Automations.ts"
import { localDay, TaskDocuments } from "../docs/TaskDocuments.ts"
import { TaskDocumentRepo } from "../docs/TaskDocumentRepo.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { MEMORY_FILE } from "../prompts/memory.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { Assistant } from "./Assistant.ts"
import { apply, cleanTopic, DEFAULT_TIME, ITEMS_LABEL, items, kindOf, LABEL, line, routine, WEEKDAYS } from "./briefText.ts"
import { DEFAULT_TIMES, routine as checkInRoutine, WEEKDAYS as CHECK_IN_WEEKDAYS } from "./checkInText.ts"
import { BRIEF_FILE, BRIEF_ITEMS_FILE } from "./memory/text.ts"
import { Memory } from "./Memory.ts"

export class Brief extends Context.Service<Brief>()("huntaway-server/assistant/Brief", {
  make: Effect.gen(function* () {
    const assistant = yield* Assistant
    const memory = yield* Memory
    const automations = yield* Automations
    const documents = yield* TaskDocuments
    const repo = yield* TaskDocumentRepo
    const tasks = yield* TaskRepo
    const db = yield* Db
    const events = yield* Events
    const settings = yield* HostSettings

    const addRoutine = Effect.fnUntraced(function* (profile: ProfileId, input: NewAutomation) {
      yield* assistant.here(profile)
      const made = yield* automations
        .create({ _tag: "Profile", id: profile }, input)
        .pipe(Effect.catchTags({ ProfileNotFound: () => Effect.fail(new NotFound({ what: "profile", id: profile })), ProjectNotFound: Effect.die }))
      return yield* automations.wire(made)
    })

    const add = Effect.fn("Brief.add")(function* (profile: ProfileId, time: string | null, weekdays: ReadonlyArray<Weekday> | null) {
      const at = time !== null && time.trim() !== "" ? time.trim() : DEFAULT_TIME
      return yield* addRoutine(profile, routine(at, weekdays !== null && weekdays.length > 0 ? weekdays : WEEKDAYS))
    })

    const addCheckIn = Effect.fn("Brief.addCheckIn")(function* (
      profile: ProfileId,
      times: ReadonlyArray<string> | null,
      weekdays: ReadonlyArray<Weekday> | null,
      google: boolean,
    ) {
      if (!(yield* settings.get).experiments?.includes("check_ins"))
        return yield* new Invalid({ field: "experiment", reason: "check-ins are an experiment: switch them on in Settings → Experiments" })
      const at = (times ?? []).map((t) => t.trim()).filter((t) => t !== "")
      return yield* addRoutine(
        profile,
        checkInRoutine(at.length > 0 ? at : DEFAULT_TIMES, weekdays !== null && weekdays.length > 0 ? weekdays : CHECK_IN_WEEKDAYS, google),
      )
    })

    const feedback = Effect.fn("Brief.feedback")(function* (
      profile: ProfileId,
      rating: BriefRating,
      item: { readonly kind: string | null; readonly topic: string | null; readonly text: string | null },
    ): Effect.fn.Return<BriefFeedback, NotFound | Invalid | Conflict | Unavailable> {
      const { dir } = yield* assistant.open(profile)
      const kind = kindOf(item.kind)
      const topic = [item.topic, item.text]
        .filter((v): v is string => v !== null)
        .map(cleanTopic)
        .find((v) => v !== "")
      if (topic === undefined) return yield* new Invalid({ field: "topic", reason: "say what the item is (its topic or text)" })
      const date = yield* memory.today
      const message =
        rating === "clear"
          ? `Take back a rating of the morning brief (${kind}: ${topic})`
          : `Rate the morning brief: ${rating === "up" ? "more" : "less"} ${kind}: ${topic}`
      const [content, commit] = yield* memory.change(dir, MEMORY_FILE, message, (now) => apply(now, rating, kind, topic, date))
      return { line: rating === "clear" ? null : line(rating, kind, topic, date), content, commit }
    })

    const fileOf = (t: Task) => Effect.map(Effect.option(memory.checked(t)), (dir) => (dir._tag === "Some" ? `${dir.value}/${BRIEF_FILE}` : null))

    const document = Effect.fn("Brief.document")(function* (id: TaskId, asked: number | undefined): Effect.fn.Return<TaskDocument, TaskNotFound | NotFound> {
      const task = yield* tasks.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      if (task.kind !== "task" || task.task_type !== "assistant") return yield* new NotFound({ what: "brief", id })
      const versions = yield* repo.versions(id, LABEL)
      const version = asked ?? versions.at(-1)?.version ?? null
      const content = version === null ? null : yield* repo.content(id, LABEL, version)
      if (asked !== undefined && content === null) return yield* new NotFound({ what: "version", id: String(asked) })
      const shownAt = versions.find((v) => v.version === version)?.created_at
      const shown = shownAt === undefined ? null : localDay(DateTime.makeUnsafe(shownAt))
      let listed: ReadonlyArray<ReturnType<typeof items>[number]> = []
      if (shown !== null) {
        const same = (yield* repo.versions(id, ITEMS_LABEL)).toReversed().find((l) => localDay(DateTime.makeUnsafe(l.created_at)) === shown)
        const text = same === undefined ? null : yield* repo.content(id, ITEMS_LABEL, same.version)
        if (text !== null) listed = items(text)
      }
      return { label: "brief", file: yield* fileOf(task), versions, version: content === null ? null : version, content, items: listed }
    })

    const keep = Effect.fn("Brief.keep")(function* (id: TaskId, endOfTurn: boolean) {
      const task = yield* tasks.get(id)
      if (task === null) return
      const whose = yield* Effect.result(assistant.whoseWorkspace(task))
      if (Result.isFailure(whose) || whose.success === null) return
      const owner = whose.success
      const file = yield* fileOf(owner)
      if (file === null) return
      const dir = file.slice(0, file.lastIndexOf("/"))
      let changed = false
      for (const [label, f] of [
        [LABEL, file],
        [ITEMS_LABEL, `${dir}/${BRIEF_ITEMS_FILE}`],
      ] as const) {
        changed = (yield* documents.keepFile(owner.id, label, f, { endOfTurn, daily: true })) || changed
        if (endOfTurn) yield* db.tx(repo.close(owner.id, label))
      }
      if (!changed) return
      const at = yield* nowTimestamp
      yield* db.tx(
        Effect.gen(function* () {
          yield* tasks.write(owner.id, { document_at: at }, at)
          const after = yield* tasks.get(owner.id)
          if (after !== null) yield* events.emit({ type: "task", task: after })
        }),
      )
    })

    return { add, addCheckIn, feedback, document, keep }
  }),
}) {
  static readonly layer = Layer.effect(Brief, Brief.make)
}
