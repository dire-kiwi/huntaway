import { Context, Effect, Layer, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, Invalid, SUBJECT_PROJECTS_MAX, SubjectId, TaskId, Unavailable } from "@huntaway/contracts"
import type {
  LearningObjective,
  LearningSubject,
  LearningSubjectDetail,
  NewSubject,
  ProfileId,
  ProjectId,
  QuizQuestion,
  SubjectPatch,
} from "@huntaway/contracts"
import type { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { ProjectNotFound } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { decide } from "./decide.ts"
import { LearningRepo } from "./LearningRepo.ts"
import type { StoredObjective, StoredSubject, SubjectColumns } from "./LearningRepo.ts"
import { startMessage } from "./text.ts"

export class SubjectNotFound extends Schema.TaggedError<SubjectNotFound, { readonly brand: unique symbol }>()("SubjectNotFound", { id: Schema.String }) {}

const NAME_MAX = 200
export const LEARNING_OFF = new Unavailable({ what: "learning", reason: "Learning is an experiment: switch it on in Settings → Experiments" })

export const learningEnabled = (settings: Context.Service.Shape<typeof HostSettings>) =>
  Effect.flatMap(settings.get, (s) => (s.experiments?.includes("learning") === true ? Effect.void : Effect.fail(LEARNING_OFF)))

export const learningEvent = (s: StoredSubject, removed = false) =>
  ({ type: "learning", profile_id: s.profile_id, project_id: s.project_id, subject_id: s.id, removed }) as const

const isMarked = (q: Pick<QuizQuestion, "mark">): boolean => q.mark !== null && q.mark !== "unanswered"
export const clientQuestion = (q: QuizQuestion): QuizQuestion => (isMarked(q) ? q : Object.assign({}, q, { expected: null, check: null }))

const checkName = (name: string) => {
  const trimmed = name.trim()
  if (trimmed === "") return Effect.fail(new Invalid({ field: "name", reason: "a subject needs a name" }))
  if (trimmed.length > NAME_MAX) return Effect.fail(new Invalid({ field: "name", reason: `a subject's name is ${NAME_MAX} characters at most` }))
  return Effect.succeed(trimmed)
}

const taken = (name: string, inProject: boolean) =>
  new Conflict({
    reason: "duplicate_name",
    detail: inProject ? `the project has a subject named ${name} already` : `the profile has a subject of no project named ${name} already`,
  })

const trimOrNull = (s: string | null | undefined): string | null => {
  const t = s?.trim() ?? ""
  return t === "" ? null : t
}

const judged = (subject: StoredSubject, objectives: ReadonlyArray<StoredObjective>, questions: ReadonlyArray<QuizQuestion>) => {
  const mine = objectives.filter((o) => o.subject_id === subject.id)
  const asked = questions.filter((q) => q.subject_id === subject.id)
  const decision = decide(mine, asked)
  const last = asked.reduce<QuizQuestion["asked_at"] | null>((at, q) => (at === null || q.asked_at > at ? q.asked_at : at), null)
  const view: LearningSubject = { ...subject, levels: decision.counts, last_asked_at: last }
  return { view, mine, asked, decision }
}

export class Learning extends Context.Service<Learning>()("huntaway-server/learning/Learning", {
  make: Effect.gen(function* () {
    const repo = yield* LearningRepo
    const taskRepo = yield* TaskRepo
    const tasks = yield* Tasks
    const runs = yield* Runs
    const deletion = yield* TaskDeletion
    const db = yield* Db
    const events = yield* Events
    const random = yield* SecureRandom.SecureRandom
    const on = learningEnabled(yield* HostSettings)

    const load = Effect.fnUntraced(function* (id: SubjectId) {
      const found = yield* repo.subject(id)
      return found === null ? yield* new SubjectNotFound({ id }) : found
    })

    const views = Effect.fnUntraced(function* (subjects: ReadonlyArray<StoredSubject>) {
      const ids = subjects.map((s) => s.id)
      const [objectives, questions] = [yield* repo.objectives(ids), yield* repo.questions(ids)]
      return subjects.map((s) => judged(s, objectives, questions))
    })

    const viewOf = Effect.fnUntraced(function* (subject: StoredSubject) {
      const [v] = yield* views([subject])
      return v === undefined ? yield* Effect.die(new Error("a subject without its view")) : v
    })

    const changed = (s: StoredSubject, removed = false) => events.emit(learningEvent(s, removed))

    const subjects = Effect.fn("Learning.subjects")(function* (of: { readonly project: ProjectId } | { readonly profile: ProfileId }) {
      yield* on
      if ("project" in of && (yield* taskRepo.project(of.project)) === null) return yield* new ProjectNotFound({ id: of.project })
      if ("profile" in of && (yield* taskRepo.profile(of.profile)) === null) return yield* new ProfileNotFound({ id: of.profile })
      return (yield* views(yield* repo.subjects(of))).map((v) => v.view)
    })

    const subject = Effect.fn("Learning.subject")(function* (id: SubjectId): Effect.fn.Return<LearningSubjectDetail, SubjectNotFound | Unavailable> {
      yield* on
      const { view, mine, asked, decision } = yield* viewOf(yield* load(id))
      const objectives = mine.map((o): LearningObjective => {
        const d = decision.objectives.get(o.id)
        return Object.assign({}, o, { level: d?.level ?? "new", counting: d?.counting ?? [], needs: d?.needs ?? null })
      })
      return { subject: view, objectives, questions: asked.map(clientQuestion), known: decision.known, final: decision.final }
    })

    const create = Effect.fn("Learning.create")(function* (input: NewSubject) {
      yield* on
      const name = yield* checkName(input.name)
      const projectId = input.project_id ?? null
      const project = projectId === null ? null : yield* taskRepo.project(projectId)
      if (projectId !== null && project === null) return yield* new ProjectNotFound({ id: projectId })
      if (project?.archived === true) return yield* new Invalid({ field: "project_id", reason: `the project "${project.name}" is archived` })
      if (project !== null && input.profile_id !== undefined && input.profile_id !== project.profile_id)
        return yield* new Invalid({ field: "profile_id", reason: `the project "${project.name}" is another profile's` })
      const profileId = project?.profile_id ?? input.profile_id
      if (profileId === undefined) return yield* new Invalid({ field: "profile_id", reason: "a subject of no project needs its profile" })
      if (project === null && (yield* taskRepo.profile(profileId)) === null) return yield* new ProfileNotFound({ id: profileId })
      const id = SubjectId.make(yield* random.uuidV4())
      const threadId = TaskId.make(yield* random.uuidV4())
      const scope = input.scope?.trim() ?? ""
      const guide = trimOrNull(input.guide)
      const model = trimOrNull(input.model)
      const build_model = trimOrNull(input.build_model)
      const projects = [...new Set(input.projects ?? [])].filter((p) => p !== projectId)
      if (projects.length > SUBJECT_PROJECTS_MAX)
        return yield* new Invalid({ field: "projects", reason: `a subject reads ${SUBJECT_PROJECTS_MAX} other projects at most` })
      for (const p of projects) {
        const other = yield* taskRepo.project(p)
        if (other === null) return yield* new ProjectNotFound({ id: p })
        if (other.profile_id !== profileId) return yield* new Invalid({ field: "projects", reason: `the project "${other.name}" is another profile's` })
        if (other.archived) return yield* new Invalid({ field: "projects", reason: `the project "${other.name}" is archived` })
      }
      const now = yield* nowTimestamp
      const made = yield* db.tx(
        Effect.gen(function* () {
          if ((yield* repo.byName(profileId, projectId, name)) !== null) return yield* taken(name, project !== null)
          const configs = yield* taskRepo.configs(profileId, project)
          yield* taskRepo.insert(
            threadId,
            {
              family: project === null ? "scratch" : "project",
              profile_id: profileId,
              project_id: projectId,
              generateTitle: false,
              columns: {
                title: name,
                title_pinned: true,
                description: scope,
                status: "todo",
                task_type: "learning",
                learning_subject_id: id,
                use_worktree: false,
                claude_config_id: configs[0] ?? null,
                model,
                effort: input.effort ?? null,
              },
            },
            now,
          )
          yield* repo.insertSubject({ id, profile_id: profileId, project_id: projectId, name, scope, guide, task_id: threadId, build_model, projects }, now)
          const [thread, stored] = [yield* taskRepo.get(threadId), yield* repo.subject(id)]
          if (thread === null || stored === null) return yield* Effect.die(new Error("the subject's rows are gone"))
          yield* events.emit({ type: "task", task: thread })
          yield* changed(stored)
          return stored
        }),
      )
      yield* runs.send(threadId, { text: startMessage({ name, scope, guide, project: project !== null }), source: "user" }).pipe(Effect.ignore)
      return (yield* viewOf(made)).view
    })

    const update = Effect.fn("Learning.update")(function* (id: SubjectId, patch: SubjectPatch) {
      yield* on
      const name = patch.name === undefined ? undefined : yield* checkName(patch.name)
      const now = yield* nowTimestamp
      const { before, after } = yield* db.tx(
        Effect.gen(function* () {
          const was = yield* load(id)
          if (name !== undefined && name.toLowerCase() !== was.name.toLowerCase() && (yield* repo.byName(was.profile_id, was.project_id, name)) !== null)
            return yield* taken(name, was.project_id !== null)
          const columns: { -readonly [K in keyof SubjectColumns]: SubjectColumns[K] } = {
            name,
            scope: patch.scope?.trim(),
            guide: patch.guide === undefined ? undefined : trimOrNull(patch.guide),
            commit: patch.commit === undefined ? undefined : trimOrNull(patch.commit),
            build_model: patch.build_model === undefined ? undefined : trimOrNull(patch.build_model),
          }
          if (patch.status !== undefined && patch.status !== was.status) {
            if (patch.status === "known") {
              const { decision } = yield* viewOf(was)
              if (!decision.known) {
                const what = decision.missing.length > 0 ? `${decision.missing.length} core objective(s) aren't solid` : "the final task isn't passed"
                return yield* new Invalid({ field: "status", reason: `the subject isn't known yet: ${what}` })
              }
              columns.known_at = now
            }
            columns.status = patch.status
          }
          yield* repo.updateSubject(id, columns, now)
          const is = yield* load(id)
          yield* changed(is)
          return { before: was, after: is }
        }),
      )
      if (after.task_id !== null && after.name !== before.name) {
        yield* tasks
          .change(after.task_id, (t) => (t.title === after.name ? null : { title: after.name }), { _tag: "Board" })
          .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
      }
      return (yield* viewOf(after)).view
    })

    const remove = Effect.fn("Learning.remove")(function* (id: SubjectId, by: Actor) {
      yield* on
      const gone = yield* load(id)
      if (gone.task_id !== null) {
        yield* deletion
          .delete(gone.task_id, { deleteBranch: false }, by)
          .pipe(Effect.catchTags({ TaskNotFound: () => Effect.void, Conflict: () => Effect.void }))
      }
      yield* db.tx(Effect.andThen(repo.deleteSubject(id), changed(gone, true)))
    })

    const ofThread = Effect.fn("Learning.ofThread")(function* (task: TaskId) {
      yield* on
      const found = yield* repo.ofThread(task)
      return found === null ? null : (yield* viewOf(found)).view
    })

    return { subjects, subject, create, update, remove, ofThread }
  }),
}) {
  static readonly layer = Layer.effect(Learning, Learning.make)
}
