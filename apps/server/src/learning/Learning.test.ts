import { assert, describe, it } from "@effect/vitest"
import { Effect, Option, Stream } from "effect"
import { SecureRandom } from "effect/crypto"
import { isOnBoard, ObjectiveId, ProfileId, ProjectId, QuestionId, SubjectId, TaskId, threadKindOf, Timestamp } from "@huntaway/contracts"
import type { BoardEvent, LearningSubject, Mark, QuestionKind } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestBoard } from "@huntaway/testing"
import { builderAgents } from "../agents/claude/launch.ts"
import { LEARNING_BUILDER } from "../prompts/learning.ts"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskRefs } from "../tasks/TaskRefs.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { Learning } from "./Learning.ts"
import { LearningRepo } from "./LearningRepo.ts"
import { startMessage } from "./text.ts"

// Learning subjects (HE-127) on the whole board's services: behind the experiment, a subject made with its thread and
// started, its levels the rule's, its answer keys kept from clients until marked, and two subjects of one project that
// don't touch each other. This test board has no ia-shim: a run is registered (its message written) and its launch gives
// up, which is what "started" means here.

const tag = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(effect), (e) => e._tag)

const switchOn = Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })).pipe(Effect.orDie)

/** A profile with a project on a git repository. */
const board = Effect.gen(function* () {
  const me = yield* (yield* Profiles).create({ name: "me" })
  const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: yield* gitRepo })
  return { me, project }
}).pipe(Effect.orDie)

/** Whether the thread's agent was started: a run was registered for it. */
const started = (id: LearningSubject["task_id"]) =>
  Effect.gen(function* () {
    if (id === null) return false
    const latest = yield* (yield* RunRepo).latest(id)
    if (Option.isSome(latest)) yield* (yield* Runs).launched(id)
    return Option.isSome(latest)
  })

const userMessages = (id: NonNullable<LearningSubject["task_id"]>) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(id)),
    (s) => s.entries.flatMap((e) => (e.item.type === "user_message" ? [e.item.text] : [])),
  ).pipe(Effect.orDie)

/** A subject's thread, which it has. */
const threadOf = (s: LearningSubject) => s.task_id ?? assert.fail("the subject has no thread")

const AT = Timestamp.make("2026-11-29T00:00:00.000Z")

/** A core objective of `subject` tested by Read and Predict. */
const addObjective = (subject: SubjectId, text: string) =>
  Effect.gen(function* () {
    const repo = yield* LearningRepo
    const id = ObjectiveId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    return yield* (yield* Db).tx(
      repo.insertObjective({ id, subject_id: subject, text, core: true, refs: [], kinds: ["read", "predict"], check: null, retired: false }, AT),
    )
  })

/** A question of `subject` on `objectives`, asked and (with a mark) marked. */
const ask = (subject: SubjectId, objectives: ReadonlyArray<ObjectiveId>, kind: QuestionKind, mark: Mark | null, final = false) =>
  Effect.gen(function* () {
    const repo = yield* LearningRepo
    const id = QuestionId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const q = yield* (yield* Db).tx(
      repo.insertQuestion(
        {
          id,
          subject_id: subject,
          objectives,
          kind,
          final,
          prompt: `A ${kind} question`,
          options: kind === "pick" ? ["A", "B"] : null,
          starter: null,
          language: null,
          expected: `The answer to a ${kind} question`,
          check: kind === "predict" ? "roadbook run chart.road" : null,
          commit: "abc1234",
          request_id: null,
        },
        AT,
      ),
    )
    if (mark !== null) yield* repo.updateQuestion(q.id, { answer: "mine", answered_at: AT, mark, feedback: "ok", marked_at: AT })
    return q
  })

/** What a call was refused with: the switch (`learning`), else its error's tag. */
const off = (e: { readonly _tag: string; readonly what?: string }) => (e._tag === "Unavailable" ? e.what : e._tag)
const refused = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(effect), off)

const run = <A, E, R>(effect: Effect.Effect<A, E, R>, noAgents = false) => effect.pipe(Effect.scoped, Effect.provide(TestBoard({ noAgents })))

describe("Learning", () => {
  it.effect("refuses everything while the experiment is off", () =>
    run(
      Effect.gen(function* () {
        const learning = yield* Learning
        const { me, project } = yield* board
        const id = SubjectId.make("s")
        assert.deepStrictEqual(
          [
            yield* refused(learning.subjects({ project: project.id })),
            yield* refused(learning.subjects({ profile: me.id })),
            yield* refused(learning.subject(id)),
            yield* refused(learning.create({ project_id: project.id, name: "The language" })),
            yield* refused(learning.update(id, { name: "x" })),
            yield* refused(learning.remove(id, Actor.user)),
            yield* refused(learning.ofThread(TaskId.make("t"))),
          ],
          ["learning", "learning", "learning", "learning", "learning", "learning", "learning"],
        )
        // Nothing was made.
        assert.deepStrictEqual(yield* (yield* LearningRepo).subjects({ project: project.id }), [])
      }),
    ),
  )

  it.effect("makes a subject with its thread in the project, off the board, and starts it", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const { me, project } = yield* board
        const made = yield* learning.create({ project_id: project.id, name: "  The language ", scope: "Read and write charts", guide: " " })
        assert.deepStrictEqual(
          [made.name, made.scope, made.guide, made.status, made.levels, made.last_asked_at, made.profile_id, made.project_id],
          ["The language", "Read and write charts", null, "learning", { new: 0, shaky: 0, solid: 0 }, null, me.id, project.id],
        )
        const thread = yield* (yield* Tasks).get(threadOf(made))
        assert.deepStrictEqual(
          [thread.key, thread.title, thread.description, thread.task_type, thread.learning_subject_id, thread.use_worktree, thread.worktree_path],
          ["RB-1", "The language", "Read and write charts", "learning", made.id, false, null],
        )
        const kind = threadKindOf(thread)
        assert.deepStrictEqual(kind, { _tag: "Learning", project_id: project.id, subject: made.id })
        assert.isFalse(isOnBoard(kind))
        // Started, on the subject.
        assert.isTrue(yield* started(made.task_id))
        assert.deepStrictEqual(yield* userMessages(thread.id), [
          startMessage({ name: "The language", scope: "Read and write charts", guide: null, project: true }),
        ])
        // It lasts: never to review, merge or Done.
        assert.strictEqual(yield* tag((yield* Tasks).update(thread.id, { status: "in_review" }, Actor.user)), "Invalid")
        // Listed for its project and its profile, and found from its thread.
        assert.deepStrictEqual(
          (yield* learning.subjects({ project: project.id })).map((s) => s.id),
          [made.id],
        )
        assert.deepStrictEqual(
          (yield* learning.subjects({ profile: me.id })).map((s) => s.id),
          [made.id],
        )
        assert.strictEqual((yield* learning.ofThread(thread.id))?.id, made.id)
        // A second of the same name (in any case) is refused; a blank name, and a project that isn't there, too.
        assert.strictEqual(yield* tag(learning.create({ project_id: project.id, name: "the LANGUAGE" })), "Conflict")
        assert.strictEqual(yield* tag(learning.create({ project_id: project.id, name: "  " })), "Invalid")
        assert.strictEqual(yield* tag(learning.create({ project_id: ProjectId.make("gone"), name: "X" })), "ProjectNotFound")
        assert.strictEqual(yield* tag(learning.subject(SubjectId.make("gone"))), "SubjectNotFound")
      }),
    ),
  )

  it.effect("makes a subject of no project: its profile's alone, its thread in no project, keyed S-<n> (HE-135)", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const { me, project } = yield* board
        const made = yield* learning.create({ profile_id: me.id, name: "Rocket engines", scope: "Why cycles differ" })
        assert.deepStrictEqual([made.name, made.profile_id, made.project_id, made.status], ["Rocket engines", me.id, null, "learning"])
        const thread = yield* (yield* Tasks).get(threadOf(made))
        assert.deepStrictEqual(
          [thread.key, thread.project_id, thread.profile_id, thread.title, thread.task_type, thread.learning_subject_id, thread.use_worktree],
          ["S-1", null, me.id, "Rocket engines", "learning", made.id, false],
        )
        const kind = threadKindOf(thread)
        assert.deepStrictEqual(kind, { _tag: "Learning", project_id: null, subject: made.id })
        assert.isFalse(isOnBoard(kind))
        // Found by its key, and numbered with the profile's scratch tasks.
        assert.strictEqual((yield* (yield* TaskRefs).resolve("S-1", { own: me.id })).id, thread.id)
        const scratch = yield* (yield* Tasks).create({ profile_id: me.id, task_type: "scratch", title: "Ask", description: "" }, Actor.user)
        assert.strictEqual(scratch.key, "S-2")
        // Started, and told it has no repository.
        assert.isTrue(yield* started(made.task_id))
        const [first] = yield* userMessages(thread.id)
        assert.strictEqual(first, startMessage({ name: "Rocket engines", scope: "Why cycles differ", guide: null, project: false }))
        assert.include(first ?? "", "It isn't a part of a project")
        // It lasts, as a project's does.
        assert.strictEqual(yield* tag((yield* Tasks).update(thread.id, { status: "in_review" }, Actor.user)), "Invalid")
        // Listed for its profile, not for the profile's project; found from its thread.
        assert.deepStrictEqual(
          (yield* learning.subjects({ profile: me.id })).map((s) => s.id),
          [made.id],
        )
        assert.deepStrictEqual(yield* learning.subjects({ project: project.id }), [])
        assert.strictEqual((yield* learning.ofThread(thread.id))?.id, made.id)
        // Its name is its profile's among its subjects of no project (in any case): a project's subject may share it.
        assert.strictEqual(yield* tag(learning.create({ profile_id: me.id, name: "rocket ENGINES" })), "Conflict")
        const inProject = yield* learning.create({ project_id: project.id, name: "Rocket engines" })
        assert.strictEqual(inProject.project_id, project.id)
        assert.strictEqual(
          yield* tag(learning.update(made.id, { name: "ROCKET engines" }).pipe(Effect.andThen(learning.create({ profile_id: me.id, name: "Rocket Engines" })))),
          "Conflict",
        )
        assert.strictEqual((yield* learning.update(made.id, { name: "Other" })).name, "Other")
        assert.strictEqual((yield* (yield* Tasks).get(thread.id)).title, "Other")
        // Neither a project nor a profile, a profile that isn't there, and a project of another profile, are refused.
        assert.strictEqual(yield* tag(learning.create({ name: "X" })), "Invalid")
        assert.strictEqual(yield* tag(learning.create({ project_id: null, name: "X" })), "Invalid")
        assert.strictEqual(yield* tag(learning.create({ profile_id: ProfileId.make("gone"), name: "X" })), "ProfileNotFound")
        const other = yield* (yield* Profiles).create({ name: "other" }).pipe(Effect.orDie)
        assert.strictEqual(yield* tag(learning.create({ project_id: project.id, profile_id: other.id, name: "X" })), "Invalid")
        // Another profile may have one of the same name.
        assert.strictEqual((yield* learning.create({ profile_id: other.id, name: "Other" })).project_id, null)
        // Removed with its thread; the project's is left.
        yield* learning.remove(made.id, Actor.user)
        assert.isNull(yield* (yield* TaskRepo).get(thread.id))
        assert.deepStrictEqual(
          (yield* learning.subjects({ profile: me.id })).map((s) => s.id),
          [inProject.id],
        )
      }),
    ),
  )

  it.effect("makes the subject on a host without agents, its thread waiting in To do", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const { project } = yield* board
        const made = yield* (yield* Learning).create({ project_id: project.id, name: "How a chart runs", guide: "learning-roadbook-runs" })
        assert.strictEqual(made.guide, "learning-roadbook-runs")
        const thread = yield* (yield* Tasks).get(threadOf(made))
        assert.deepStrictEqual([thread.status, yield* started(made.task_id)], ["todo", false])
      }),
      true,
    ),
  )

  it.effect("works the levels out from the questions, and keeps the answer key from a client until a question is marked", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const { project } = yield* board
        const s = yield* learning.create({ project_id: project.id, name: "The language" })
        const o1 = yield* addObjective(s.id, "Say which state a chart ends in")
        const o2 = yield* addObjective(s.id, "Write a machine that passes roadbook check")
        assert.deepStrictEqual([o1.number, o2.number], [1, 2])
        yield* ask(s.id, [o1.id], "read", "correct")
        yield* ask(s.id, [o2.id], "read", "wrong")
        yield* ask(s.id, [o1.id], "predict", "correct")
        const open = yield* ask(s.id, [o2.id], "predict", null)
        const d = yield* learning.subject(s.id)
        assert.deepStrictEqual(
          d.objectives.map((o) => [o.number, o.level]),
          [
            [1, "solid"],
            [2, "shaky"],
          ],
        )
        assert.deepStrictEqual([d.subject.levels, d.subject.last_asked_at, d.known, d.final], [{ new: 0, shaky: 1, solid: 1 }, AT, false, null])
        // The marked questions show their answer key and check; the open one shows neither.
        assert.deepStrictEqual(
          d.questions.map((q) => [q.number, q.expected !== null, q.check !== null]),
          [
            [1, true, false],
            [2, true, false],
            [3, true, true],
            [4, false, false],
          ],
        )
        // Nor does one closed unanswered, which may be asked again.
        yield* (yield* LearningRepo).updateQuestion(open.id, { mark: "unanswered", marked_at: AT })
        assert.isNull((yield* learning.subject(s.id)).questions[3]?.expected)
        // Known is the rule's to say: refused until every core objective is solid and the final task passed.
        assert.strictEqual(yield* tag(learning.update(s.id, { status: "known" })), "Invalid")
        yield* ask(s.id, [o2.id], "read", "correct")
        yield* ask(s.id, [o1.id], "pick", "partly")
        yield* ask(s.id, [o2.id], "predict", "correct")
        assert.strictEqual(yield* tag(learning.update(s.id, { status: "known" })), "Invalid")
        const final = yield* ask(s.id, [o1.id, o2.id], "write", "correct", true)
        const after = yield* learning.subject(s.id)
        assert.deepStrictEqual([after.known, after.final, after.subject.levels], [true, final.id, { new: 0, shaky: 0, solid: 2 }])
        const known = yield* learning.update(s.id, { status: "known" })
        assert.deepStrictEqual([known.status, known.known_at !== null], ["known", true])
        // Paused and back, as a sitting ends and another starts.
        assert.strictEqual((yield* learning.update(s.id, { status: "paused" })).status, "paused")
      }),
    ),
  )

  it.effect("renames its thread with it, and tells the boards of each change", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const { project } = yield* board
        const watch = yield* (yield* Events).watch(undefined)
        const s = yield* learning.create({ project_id: project.id, name: "The language" })
        const renamed = yield* learning.update(s.id, { name: "Roadbook: the language", scope: "Charts", commit: " abc1234 " })
        assert.deepStrictEqual([renamed.name, renamed.scope, renamed.commit], ["Roadbook: the language", "Charts", "abc1234"])
        assert.strictEqual((yield* (yield* Tasks).get(threadOf(s))).title, "Roadbook: the language")
        yield* learning.remove(s.id, Actor.user)
        const seen = yield* watch.live.pipe(
          Stream.filter((e: BoardEvent) => e.type === "learning"),
          Stream.take(3),
          Stream.runCollect,
        )
        assert.deepStrictEqual(
          seen.map((e) => (e.type === "learning" ? [e.subject_id, e.project_id, e.removed] : e.type)),
          [
            [s.id, project.id, false],
            [s.id, project.id, false],
            [s.id, project.id, true],
          ],
        )
      }),
    ),
  )

  // HE-134
  it.effect("has two models: its thread's own, and the one its guide and questions are built on, as the thread's builder", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const facts = yield* LaunchFacts
        const { me, project } = yield* board
        // Neither given: the thread inherits its model, and builds on it too.
        const plain = yield* learning.create({ project_id: project.id, name: "How a chart runs", model: " ", build_model: "" })
        assert.deepStrictEqual([plain.build_model, (yield* (yield* Tasks).get(threadOf(plain))).model], [null, null])
        const alone = (yield* facts.claude((yield* fakeAgent({ task: threadOf(plain) })).run, "go")).spec
        assert.isFalse(alone.args.includes("--agents"))
        assert.notInclude(alone.systemPrompt, LEARNING_BUILDER)
        // Both given: the thread talks on one, and has the builder on the other.
        const s = yield* learning.create({ project_id: project.id, name: "The language", model: " sonnet ", build_model: " claude-opus-5-5 " })
        assert.deepStrictEqual([s.build_model, (yield* (yield* Tasks).get(threadOf(s))).model], ["claude-opus-5-5", "sonnet"])
        assert.strictEqual((yield* learning.subject(s.id)).subject.build_model, "claude-opus-5-5")
        const launched = (yield* facts.claude((yield* fakeAgent({ task: threadOf(s) })).run, "go")).spec
        assert.strictEqual(launched.args[launched.args.indexOf("--model") + 1], "sonnet")
        assert.strictEqual(launched.args[launched.args.indexOf("--agents") + 1], yield* builderAgents("claude-opus-5-5"))
        assert.include(launched.systemPrompt, `another model than yours, claude-opus-5-5, which you have as the subagent \`${LEARNING_BUILDER}\``)
        // Changed, its thread's next run builds with the new one; cleared, the thread builds for itself again.
        assert.strictEqual((yield* learning.update(s.id, { build_model: "opus" })).build_model, "opus")
        const next = (yield* facts.claude((yield* fakeAgent({ task: threadOf(s) })).run, "go")).spec
        assert.strictEqual(next.args[next.args.indexOf("--agents") + 1], yield* builderAgents("opus"))
        assert.strictEqual((yield* learning.update(s.id, { build_model: " " })).build_model, null)
        const cleared = (yield* facts.claude((yield* fakeAgent({ task: threadOf(s) })).run, "go")).spec
        assert.isFalse(cleared.args.includes("--agents"))
        assert.notInclude(cleared.systemPrompt, LEARNING_BUILDER)
        // A change that doesn't name it leaves it.
        yield* learning.update(s.id, { build_model: "opus" })
        assert.strictEqual((yield* learning.update(s.id, { scope: "Charts" })).build_model, "opus")
        // HE-135: a subject of no project has its builder too, told there's no repository.
        const rockets = yield* learning.create({ profile_id: me.id, name: "Rocket engines", build_model: "opus" })
        const sourced = (yield* facts.claude((yield* fakeAgent({ task: threadOf(rockets) })).run, "go")).spec
        assert.strictEqual(sourced.args[sourced.args.indexOf("--agents") + 1], yield* builderAgents("opus", false))
        assert.notStrictEqual(yield* builderAgents("opus", false), yield* builderAgents("opus"))
        assert.include(sourced.systemPrompt, "have it survey the subject's sources")
      }),
    ),
  )

  it.effect("runs its thread on the effort given, and has it read the other projects given (HE-138)", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const facts = yield* LaunchFacts
        const projects = yield* Projects
        const { me, project } = yield* board
        const shop = yield* projects.create({ profile_id: me.id, name: "Shop", key: "SH", repo_path: yield* gitRepo })
        const old = yield* projects.create({ profile_id: me.id, name: "Old", key: "OL", repo_path: yield* gitRepo })
        const you = yield* (yield* Profiles).create({ name: "you" })
        const theirs = yield* projects.create({ profile_id: you.id, name: "Theirs", key: "TH", repo_path: yield* gitRepo })
        // Neither given: the thread has the host's effort, and reads no other project.
        const plain = yield* learning.create({ project_id: project.id, name: "How a chart runs" })
        assert.deepStrictEqual([plain.projects, (yield* (yield* Tasks).get(threadOf(plain))).effort], [[], null])
        const alone = (yield* facts.claude((yield* fakeAgent({ task: threadOf(plain) })).run, "go")).spec
        assert.isFalse(alone.args.includes("--effort"))
        assert.notInclude(alone.systemPrompt, "to read as well")
        // Given: its own project and a repeat are dropped from the list, the rest kept in their order.
        const s = yield* learning.create({ profile_id: me.id, name: "Effect", effort: "high", projects: [old.id, shop.id, old.id] })
        assert.deepStrictEqual(s.projects, [old.id, shop.id])
        assert.strictEqual((yield* (yield* Tasks).get(threadOf(s))).effort, "high")
        const own = yield* learning.create({ project_id: project.id, name: "The language", projects: [project.id, shop.id] })
        assert.deepStrictEqual((yield* learning.subject(own.id)).subject.projects, [shop.id])
        // Its launch has their repositories, and its prompt names them; one archived since is left out.
        yield* projects.update(old.id, { archived: true })
        const launched = (yield* facts.claude((yield* fakeAgent({ task: threadOf(s) })).run, "go")).spec
        assert.strictEqual(launched.args[launched.args.indexOf("--effort") + 1], "high")
        assert.include(launched.args, shop.repo_path)
        assert.notInclude(launched.args, old.repo_path)
        assert.include(
          launched.systemPrompt,
          `another project of the board to read as well, for where it is used or for examples of it:\n- Shop (key SH, id ${shop.id}, repository ${shop.repo_path}`,
        )
        // Another profile's, an archived one, or one that isn't there, is refused, as are too many.
        assert.strictEqual(yield* tag(learning.create({ profile_id: me.id, name: "A", projects: [theirs.id] })), "Invalid")
        assert.strictEqual(yield* tag(learning.create({ profile_id: me.id, name: "B", projects: [old.id] })), "Invalid")
        assert.strictEqual(yield* tag(learning.create({ profile_id: me.id, name: "C", projects: [ProjectId.make("gone")] })), "ProjectNotFound")
        const many = Array.from({ length: 9 }, (_, i) => ProjectId.make(`p${i}`))
        assert.strictEqual(yield* tag(learning.create({ profile_id: me.id, name: "D", projects: many })), "Invalid")
      }),
    ),
  )

  it.effect("keeps two subjects of a project apart: removing one leaves the other whole", () =>
    run(
      Effect.gen(function* () {
        yield* switchOn
        const learning = yield* Learning
        const { project } = yield* board
        const a = yield* learning.create({ project_id: project.id, name: "The language" })
        const b = yield* learning.create({ project_id: project.id, name: "How a chart runs" })
        assert.notStrictEqual(a.task_id, b.task_id)
        const oa = yield* addObjective(a.id, "Read a chart")
        const ob = yield* addObjective(b.id, "Follow a run")
        // Objectives are numbered in their own subject.
        assert.deepStrictEqual([oa.number, ob.number], [1, 1])
        yield* ask(a.id, [oa.id], "read", "correct")
        yield* ask(b.id, [ob.id], "read", "correct")
        yield* ask(b.id, [ob.id], "pick", "wrong")
        const before = yield* learning.subject(b.id)
        assert.deepStrictEqual(
          before.questions.map((q) => q.number),
          [1, 2],
        )
        // An answer on one subject's objective is nothing to the other's.
        assert.deepStrictEqual(
          [(yield* learning.subject(a.id)).subject.levels, before.subject.levels],
          [
            { new: 0, shaky: 1, solid: 0 },
            { new: 0, shaky: 1, solid: 0 },
          ],
        )
        yield* learning.remove(a.id, Actor.user)
        // The one removed is gone, with its thread, objectives and questions.
        assert.strictEqual(yield* tag(learning.subject(a.id)), "SubjectNotFound")
        assert.isNull(yield* (yield* TaskRepo).get(threadOf(a)))
        assert.deepStrictEqual(yield* (yield* LearningRepo).objectives([a.id]), [])
        assert.deepStrictEqual(yield* (yield* LearningRepo).questions([a.id]), [])
        // The other is as it was, its thread too.
        assert.deepStrictEqual(yield* learning.subject(b.id), before)
        assert.isNotNull(yield* (yield* TaskRepo).get(threadOf(b)))
        assert.deepStrictEqual(
          (yield* learning.subjects({ project: project.id })).map((s) => s.id),
          [b.id],
        )
        // And the first's name is free again.
        assert.strictEqual((yield* learning.create({ project_id: project.id, name: "The language" })).name, "The language")
      }),
    ),
  )
})
