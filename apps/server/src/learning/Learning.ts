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

// Learning subjects (HE-127, docs/plan/16-learning.md): a profile has as many as the user likes, each a part of one of
// its projects or of none (HE-135), each learnt on its own in its own thread (`task_type` `learning`, in the subject's
// project if it has one, off the board's columns), with its own objectives and record. The levels and whether a subject
// is known are the rule's (`decide`), worked out on every read. Everything here refuses while the `learning` experiment
// is off.

export class SubjectNotFound extends Schema.TaggedError<SubjectNotFound, { readonly brand: unique symbol }>()("SubjectNotFound", { id: Schema.String }) {}

/** The longest a subject's name may be. */
const NAME_MAX = 200

/** Why the experiment's switch refuses. */
export const LEARNING_OFF = new Unavailable({ what: "learning", reason: "Learning is an experiment: switch it on in Settings → Experiments" })

/** Whether a question's answer may be shown: once it's marked (an unanswered one may be asked again). */
const isMarked = (q: Pick<QuizQuestion, "mark">): boolean => q.mark !== null && q.mark !== "unanswered"

/** A question as a client gets it: its answer key and check only once it's marked. */
export const clientQuestion = (q: QuizQuestion): QuizQuestion => (isMarked(q) ? q : Object.assign({}, q, { expected: null, check: null }))

/** A subject's name, trimmed, or why it can't be one. */
const checkName = (name: string) =>
  Effect.gen(function* () {
    const trimmed = name.trim()
    if (trimmed === "") return yield* new Invalid({ field: "name", reason: "a subject needs a name" })
    if (trimmed.length > NAME_MAX) return yield* new Invalid({ field: "name", reason: `a subject's name is ${NAME_MAX} characters at most` })
    return trimmed
  })

const taken = (name: string, inProject: boolean) =>
  new Conflict({
    reason: "duplicate_name",
    detail: inProject ? `the project has a subject named ${name} already` : `the profile has a subject of no project named ${name} already`,
  })

/** A blank guide is none. */
const guideOf = (guide: string | null | undefined): string | null => {
  const g = guide?.trim() ?? ""
  return g === "" ? null : g
}

/** HE-134: a blank model is none: the thread's own (or, for the thread, the one it inherits). */
const modelOf = (model: string | null | undefined): string | null => {
  const m = model?.trim() ?? ""
  return m === "" ? null : m
}

/** One subject's objectives and questions, with what the rule makes of them. */
const judged = (subject: StoredSubject, objectives: ReadonlyArray<StoredObjective>, questions: ReadonlyArray<QuizQuestion>) => {
  const mine = objectives.filter((o) => o.subject_id === subject.id)
  const asked = questions.filter((q) => q.subject_id === subject.id)
  const decision = decide(mine, asked)
  const last = asked.reduce<QuizQuestion["asked_at"] | null>((at, q) => (at === null || q.asked_at > at ? q.asked_at : at), null)
  const view: LearningSubject = { ...subject, levels: decision.counts, last_asked_at: last }
  return { view, mine, asked, decision }
}

export interface LearningShape {
  /** A project's subjects, or a profile's (every project's, and those of no project), oldest first, with their levels. */
  readonly subjects: (
    of: { readonly project: ProjectId } | { readonly profile: ProfileId },
  ) => Effect.Effect<ReadonlyArray<LearningSubject>, ProjectNotFound | ProfileNotFound | Unavailable>
  /** A subject with its objectives and questions as a client gets them (`clientQuestion`), and whether the rule says it's known. */
  readonly subject: (id: SubjectId) => Effect.Effect<LearningSubjectDetail, SubjectNotFound | Unavailable>
  /**
   * Makes a subject and its thread in one transaction (`task` and `learning` events), then starts the thread on the
   * subject. Of a project, or (HE-135) of a profile alone, its thread in no project. HE-134: the thread runs on `model`,
   * and the subject's guide and questions are built on `build_model`. HE-138: and with `effort`, reading `projects` too. A thread that can't start (a host without agents)
   * is left in To do: the subject is made all the same.
   */
  readonly create: (input: NewSubject) => Effect.Effect<LearningSubject, ProjectNotFound | ProfileNotFound | Invalid | Conflict | Unavailable>
  /** Changes a subject (its thread is renamed with it). `known` only while the rule says it is. Emits `learning`. */
  readonly update: (id: SubjectId, patch: SubjectPatch) => Effect.Effect<LearningSubject, SubjectNotFound | Invalid | Conflict | Unavailable>
  /** Deletes a subject's thread (its agent stopped), then the subject with its objectives and questions. Emits `learning`. */
  readonly remove: (id: SubjectId, by: Actor) => Effect.Effect<void, SubjectNotFound | Unavailable>
  /** The subject whose thread `task` is, if it's one. */
  readonly ofThread: (task: TaskId) => Effect.Effect<LearningSubject | null, Unavailable>
}

export class Learning extends Context.Service<Learning, LearningShape>()("huntaway-server/learning/Learning") {
  static readonly layer = Layer.effect(
    Learning,
    Effect.gen(function* () {
      const repo = yield* LearningRepo
      const taskRepo = yield* TaskRepo
      const tasks = yield* Tasks
      const runs = yield* Runs
      const deletion = yield* TaskDeletion
      const settings = yield* HostSettings
      const db = yield* Db
      const events = yield* Events
      const random = yield* SecureRandom.SecureRandom

      /** Refuses while the `learning` experiment is off. */
      const on = Effect.flatMap(settings.get, (s) => (s.experiments?.includes("learning") === true ? Effect.void : Effect.fail(LEARNING_OFF)))

      const load = Effect.fnUntraced(function* (id: SubjectId) {
        const found = yield* repo.subject(id)
        if (found === null) return yield* new SubjectNotFound({ id })
        return found
      })

      /** Subjects with their levels. */
      const views = Effect.fnUntraced(function* (subjects: ReadonlyArray<StoredSubject>) {
        const ids = subjects.map((s) => s.id)
        const objectives = yield* repo.objectives(ids)
        const questions = yield* repo.questions(ids)
        return subjects.map((s) => judged(s, objectives, questions))
      })
      const viewOf = Effect.fnUntraced(function* (subject: StoredSubject) {
        const [v] = yield* views([subject])
        if (v === undefined) return yield* Effect.die(new Error("a subject without its view"))
        return v
      })

      /** Tells the boards a subject changed (after the commit, inside a transaction). */
      const changed = (s: StoredSubject, removed = false) =>
        events.emit({ type: "learning", profile_id: s.profile_id, project_id: s.project_id, subject_id: s.id, removed })

      const subjects = Effect.fn("Learning.subjects")(function* (of: { readonly project: ProjectId } | { readonly profile: ProfileId }) {
        yield* on
        if ("project" in of && (yield* taskRepo.project(of.project)) === null) return yield* new ProjectNotFound({ id: of.project })
        if ("profile" in of && (yield* taskRepo.profile(of.profile)) === null) return yield* new ProfileNotFound({ id: of.profile })
        return (yield* views(yield* repo.subjects(of))).map((v) => v.view)
      })

      const subject = Effect.fn("Learning.subject")(function* (id: SubjectId) {
        yield* on
        const { view, mine, asked, decision } = yield* viewOf(yield* load(id))
        const objectives = mine.map((o): LearningObjective => {
          const d = decision.objectives.get(o.id)
          return Object.assign({}, o, { level: d?.level ?? "new", counting: d?.counting ?? [], needs: d?.needs ?? null })
        })
        const detail: LearningSubjectDetail = { subject: view, objectives, questions: asked.map(clientQuestion), known: decision.known, final: decision.final }
        return detail
      })

      const create = Effect.fn("Learning.create")(function* (input: NewSubject) {
        yield* on
        const name = yield* checkName(input.name)
        // Its project, or none (HE-135): then its profile is the one given.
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
        const guide = guideOf(input.guide)
        // HE-134: its thread's own model, which talks with the user, and the one its guide and questions are built on.
        const model = modelOf(input.model)
        const build_model = modelOf(input.build_model)
        // HE-138: the other projects its thread reads, each its profile's and not archived; its own is its already.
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
                // One in no project is numbered with its profile's scratch tasks (`S-<n>`).
                family: project === null ? "scratch" : "project",
                profile_id: profileId,
                project_id: projectId,
                generateTitle: false,
                // Its title is its subject's, and stays so (renamed with it).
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
            const thread = yield* taskRepo.get(threadId)
            const stored = yield* repo.subject(id)
            if (thread === null || stored === null) return yield* Effect.die(new Error("the subject's rows are gone"))
            yield* events.emit({ type: "task", task: thread })
            yield* changed(stored)
            return stored
          }),
        )
        // Its agent starts on the subject. Refused (no agents here, say), the thread waits in To do for the user's message.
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
            if (name !== undefined && name.toLowerCase() !== was.name.toLowerCase()) {
              if ((yield* repo.byName(was.profile_id, was.project_id, name)) !== null) return yield* taken(name, was.project_id !== null)
            }
            const columns: { -readonly [K in keyof SubjectColumns]: SubjectColumns[K] } = {
              name,
              scope: patch.scope?.trim(),
              guide: patch.guide === undefined ? undefined : guideOf(patch.guide),
              commit: patch.commit === undefined ? undefined : patch.commit?.trim() || null,
              build_model: patch.build_model === undefined ? undefined : modelOf(patch.build_model),
            }
            if (patch.status !== undefined && patch.status !== was.status) {
              // Known is the rule's to say, not anyone's choice.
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
        // Its thread is named after it.
        if (after.task_id !== null && after.name !== before.name) {
          const title = after.name
          yield* tasks
            .change(after.task_id, (t) => (t.title === title ? null : { title }), { _tag: "Board" })
            .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
        }
        return (yield* viewOf(after)).view
      })

      const remove = Effect.fn("Learning.remove")(function* (id: SubjectId, by: Actor) {
        yield* on
        const gone = yield* load(id)
        // Its thread first (its agent stopped), so no run of it works on a subject that's gone.
        if (gone.task_id !== null) {
          yield* deletion
            .delete(gone.task_id, { deleteBranch: false }, by)
            .pipe(Effect.catchTags({ TaskNotFound: () => Effect.void, Conflict: () => Effect.void }))
        }
        yield* db.tx(
          Effect.gen(function* () {
            yield* repo.deleteSubject(id)
            yield* changed(gone, true)
          }),
        )
      })

      const ofThread = Effect.fn("Learning.ofThread")(function* (task: TaskId) {
        yield* on
        const found = yield* repo.ofThread(task)
        return found === null ? null : (yield* viewOf(found)).view
      })

      return Learning.of({ subjects, subject, create, update, remove, ofThread })
    }),
  )
}
