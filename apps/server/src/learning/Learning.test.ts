import { assert, describe, it } from "@effect/vitest"
import { Effect, Option, Stream } from "effect"
import type { Layer, Scope } from "effect"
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

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)
const tag = <A, E extends { readonly _tag: string }, R>(fx: Effect.Effect<A, E, R>) => die(Effect.map(Effect.flip(fx), (e) => e._tag))
const refused = <A, E extends { readonly _tag: string; readonly what?: string }, R>(fx: Effect.Effect<A, E, R>) =>
  die(Effect.map(Effect.flip(fx), (e) => (e._tag === "Unavailable" ? e.what : e._tag)))
const switchOn = die(Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })))

const started = (id: LearningSubject["task_id"]) =>
  Effect.gen(function* () {
    if (id === null) return false
    const latest = yield* (yield* RunRepo).latest(id)
    if (Option.isSome(latest)) yield* (yield* Runs).launched(id)
    return Option.isSome(latest)
  })
const userMessages = (id: NonNullable<LearningSubject["task_id"]>) =>
  die(Effect.flatMap(Threads, (t) => Effect.map(t.stored(id), (s) => s.entries.flatMap((e) => (e.item.type === "user_message" ? [e.item.text] : [])))))
const threadOf = (s: LearningSubject) => s.task_id ?? assert.fail("the subject has no thread")
const claudeSpec = (s: LearningSubject) =>
  Effect.flatMap(fakeAgent({ task: threadOf(s) }), ({ run }) =>
    Effect.map(
      Effect.flatMap(LaunchFacts, (f) => f.claude(run, "go")),
      (r) => r.spec,
    ),
  )
const flag = (spec: { readonly args: ReadonlyArray<string> }, name: string) => spec.args[spec.args.indexOf(name) + 1]
const AT = Timestamp.make("2026-11-29T00:00:00.000Z")
const addObjective = (subject: SubjectId, text: string) =>
  Effect.gen(function* () {
    const id = ObjectiveId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const o = { id, subject_id: subject, text, core: true, refs: [], kinds: ["read", "predict"] as const, check: null, retired: false }
    return yield* (yield* Db).tx((yield* LearningRepo).insertObjective(o, AT))
  })
const NULLS = { starter: null, language: null, commit: "abc1234", request_id: null } as const
const ask = (subject: SubjectId, objectives: ReadonlyArray<ObjectiveId>, kind: QuestionKind, mark: Mark | null, final = false) =>
  Effect.gen(function* () {
    const repo = yield* LearningRepo
    const id = QuestionId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const opts = { options: kind === "pick" ? ["A", "B"] : null, check: kind === "predict" ? "roadbook run chart.road" : null }
    const text = { prompt: `A ${kind} question`, expected: `The answer to a ${kind} question` }
    const q = yield* (yield* Db).tx(repo.insertQuestion({ id, subject_id: subject, objectives, kind, final, ...text, ...opts, ...NULLS }, AT))
    if (mark !== null) yield* repo.updateQuestion(q.id, { answer: "mine", answered_at: AT, mark, feedback: "ok", marked_at: AT })
    return q
  })

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const makeCtx = Effect.gen(function* () {
  const me = yield* die((yield* Profiles).create({ name: "me" }))
  const project = yield* die((yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: yield* die(gitRepo) }))
  return { learning: yield* Learning, me, project, tasks: yield* Tasks, repo: yield* LearningRepo }
})
const test = <A>(
  name: string,
  f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>,
  opts: { on?: boolean; noAgents?: boolean } = {},
) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      if (opts.on !== false) yield* switchOn
      const ctx = yield* makeCtx
      return yield* Effect.gen(() => f(ctx))
    }).pipe(Effect.scoped, Effect.provide(TestBoard({ noAgents: opts.noAgents ?? false }))),
  )

const testOff = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  test(name, f, { on: false })
const testNoAgents = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  test(name, f, { noAgents: true })

describe("Learning", () => {
  testOff("refuses everything while the experiment is off", function* ({ learning, me, project, repo }) {
    const id = SubjectId.make("s")
    is(yield* refused(learning.subjects({ project: project.id })), "learning")
    is(yield* refused(learning.subjects({ profile: me.id })), "learning")
    is(yield* refused(learning.subject(id)), "learning")
    is(yield* refused(learning.create({ project_id: project.id, name: "The language" })), "learning")
    is(yield* refused(learning.update(id, { name: "x" })), "learning")
    is(yield* refused(learning.remove(id, Actor.user)), "learning")
    is(yield* refused(learning.ofThread(TaskId.make("t"))), "learning")
    eq(yield* repo.subjects({ project: project.id }), [])
  })
  test("makes a subject with its thread in the project, off the board, and starts it", function* ({ learning, me, project, tasks }) {
    const made = yield* learning.create({ project_id: project.id, name: "  The language ", scope: "Read and write charts", guide: " " })
    eq([made.name, made.scope, made.guide, made.status, made.last_asked_at], ["The language", "Read and write charts", null, "learning", null])
    eq([made.profile_id, made.project_id, made.levels], [me.id, project.id, { new: 0, shaky: 0, solid: 0 }])
    const t = yield* tasks.get(threadOf(made))
    eq(
      [t.key, t.title, t.description, t.task_type, t.learning_subject_id, t.use_worktree, t.worktree_path],
      ["RB-1", "The language", "Read and write charts", "learning", made.id, false, null],
    )
    const kind = threadKindOf(t)
    eq([kind, isOnBoard(kind), yield* started(made.task_id)], [{ _tag: "Learning", project_id: project.id, subject: made.id }, false, true])
    eq(yield* userMessages(t.id), [startMessage({ name: "The language", scope: "Read and write charts", guide: null, project: true })])
    is(yield* tag(tasks.update(t.id, { status: "in_review" }, Actor.user)), "Invalid")
    const ids = [
      (yield* learning.subjects({ project: project.id })).map((s) => s.id),
      (yield* learning.subjects({ profile: me.id })).map((s) => s.id),
      (yield* learning.ofThread(t.id))?.id,
    ]
    eq(ids, [[made.id], [made.id], made.id])
    is(yield* tag(learning.create({ project_id: project.id, name: "the LANGUAGE" })), "Conflict")
    is(yield* tag(learning.create({ project_id: project.id, name: "  " })), "Invalid")
    is(yield* tag(learning.create({ project_id: ProjectId.make("gone"), name: "X" })), "ProjectNotFound")
    is(yield* tag(learning.subject(SubjectId.make("gone"))), "SubjectNotFound")
  })
  test("makes a subject of no project: its profile's alone, its thread in no project, keyed S-<n> (HE-135)", function* ({ learning, me, project, tasks }) {
    const made = yield* learning.create({ profile_id: me.id, name: "Rocket engines", scope: "Why cycles differ" })
    eq([made.name, made.profile_id, made.project_id, made.status], ["Rocket engines", me.id, null, "learning"])
    const t = yield* tasks.get(threadOf(made))
    eq(
      [t.key, t.project_id, t.profile_id, t.title, t.task_type, t.learning_subject_id, t.use_worktree],
      ["S-1", null, me.id, "Rocket engines", "learning", made.id, false],
    )
    const kind = threadKindOf(t)
    eq([kind, isOnBoard(kind)], [{ _tag: "Learning", project_id: null, subject: made.id }, false])
    is((yield* (yield* TaskRefs).resolve("S-1", { own: me.id })).id, t.id)
    is((yield* tasks.create({ profile_id: me.id, task_type: "scratch", title: "Ask", description: "" }, Actor.user)).key, "S-2")
    assert.isTrue(yield* started(made.task_id))
    const [first] = yield* userMessages(t.id)
    is(first, startMessage({ name: "Rocket engines", scope: "Why cycles differ", guide: null, project: false }))
    assert.include(first ?? "", "It isn't a part of a project")
    is(yield* tag(tasks.update(t.id, { status: "in_review" }, Actor.user)), "Invalid")
    const ids = [
      (yield* learning.subjects({ profile: me.id })).map((s) => s.id),
      yield* learning.subjects({ project: project.id }),
      (yield* learning.ofThread(t.id))?.id,
    ]
    eq(ids, [[made.id], [], made.id])
    is(yield* tag(learning.create({ profile_id: me.id, name: "rocket ENGINES" })), "Conflict")
    const inProject = yield* learning.create({ project_id: project.id, name: "Rocket engines" })
    is(inProject.project_id, project.id)
    is(
      yield* tag(learning.update(made.id, { name: "ROCKET engines" }).pipe(Effect.andThen(learning.create({ profile_id: me.id, name: "Rocket Engines" })))),
      "Conflict",
    )
    eq([(yield* learning.update(made.id, { name: "Other" })).name, (yield* tasks.get(t.id)).title], ["Other", "Other"])
    const other = yield* die((yield* Profiles).create({ name: "other" }))
    is(yield* tag(learning.create({ name: "X" })), "Invalid")
    is(yield* tag(learning.create({ project_id: null, name: "X" })), "Invalid")
    is(yield* tag(learning.create({ profile_id: ProfileId.make("gone"), name: "X" })), "ProfileNotFound")
    is(yield* tag(learning.create({ project_id: project.id, profile_id: other.id, name: "X" })), "Invalid")
    is((yield* learning.create({ profile_id: other.id, name: "Other" })).project_id, null)
    yield* learning.remove(made.id, Actor.user)
    eq([yield* (yield* TaskRepo).get(t.id), (yield* learning.subjects({ profile: me.id })).map((s) => s.id)], [null, [inProject.id]])
  })
  testNoAgents("makes the subject on a host without agents, its thread waiting in To do", function* ({ learning, project, tasks }) {
    const made = yield* learning.create({ project_id: project.id, name: "How a chart runs", guide: "learning-roadbook-runs" })
    eq([made.guide, (yield* tasks.get(threadOf(made))).status, yield* started(made.task_id)], ["learning-roadbook-runs", "todo", false])
  })
  test("works the levels out from the questions, and keeps the answer key from a client until a question is marked", function* ({ learning, project, repo }) {
    const s = yield* learning.create({ project_id: project.id, name: "The language" })
    const [o1, o2] = [yield* addObjective(s.id, "Say which state a chart ends in"), yield* addObjective(s.id, "Write a machine that passes roadbook check")]
    eq([o1.number, o2.number], [1, 2])
    yield* ask(s.id, [o1.id], "read", "correct")
    yield* ask(s.id, [o2.id], "read", "wrong")
    yield* ask(s.id, [o1.id], "predict", "correct")
    const open = yield* ask(s.id, [o2.id], "predict", null)
    const d = yield* learning.subject(s.id)
    eq(
      d.objectives.map((o) => `${o.number}:${o.level}`),
      ["1:solid", "2:shaky"],
    )
    eq([d.subject.levels, d.subject.last_asked_at, d.known, d.final], [{ new: 0, shaky: 1, solid: 1 }, AT, false, null])
    eq(
      d.questions.map((q) => `${q.number}:${q.expected !== null}:${q.check !== null}`),
      ["1:true:false", "2:true:false", "3:true:true", "4:false:false"],
    )
    yield* repo.updateQuestion(open.id, { mark: "unanswered", marked_at: AT })
    eq([(yield* learning.subject(s.id)).questions[3]?.expected, yield* tag(learning.update(s.id, { status: "known" }))], [null, "Invalid"])
    yield* ask(s.id, [o2.id], "read", "correct")
    yield* ask(s.id, [o1.id], "pick", "partly")
    yield* ask(s.id, [o2.id], "predict", "correct")
    is(yield* tag(learning.update(s.id, { status: "known" })), "Invalid")
    const final = yield* ask(s.id, [o1.id, o2.id], "write", "correct", true)
    const after = yield* learning.subject(s.id)
    eq([after.known, after.final, after.subject.levels], [true, final.id, { new: 0, shaky: 0, solid: 2 }])
    const known = yield* learning.update(s.id, { status: "known" })
    eq([known.status, known.known_at !== null, (yield* learning.update(s.id, { status: "paused" })).status], ["known", true, "paused"])
  })
  test("renames its thread with it, and tells the boards of each change", function* ({ learning, project, tasks }) {
    const watch = yield* (yield* Events).watch(undefined)
    const s = yield* learning.create({ project_id: project.id, name: "The language" })
    const renamed = yield* learning.update(s.id, { name: "Roadbook: the language", scope: "Charts", commit: " abc1234 " })
    eq(
      [renamed.name, renamed.scope, renamed.commit, (yield* tasks.get(threadOf(s))).title],
      ["Roadbook: the language", "Charts", "abc1234", "Roadbook: the language"],
    )
    yield* learning.remove(s.id, Actor.user)
    const seen = yield* watch.live.pipe(
      Stream.filter((e: BoardEvent) => e.type === "learning"),
      Stream.take(3),
      Stream.runCollect,
    )
    const k = `${s.id}:${project.id}`
    eq(
      seen.map((e) => (e.type === "learning" ? `${e.subject_id}:${e.project_id}:${e.removed}` : e.type)),
      [`${k}:false`, `${k}:false`, `${k}:true`],
    )
  })
  test("has two models: its thread's own, and the one its guide and questions are built on, as the thread's builder", function* ({
    learning,
    me,
    project,
    tasks,
  }) {
    const plain = yield* learning.create({ project_id: project.id, name: "How a chart runs", model: " ", build_model: "" })
    eq([plain.build_model, (yield* tasks.get(threadOf(plain))).model], [null, null])
    const alone = yield* claudeSpec(plain)
    assert.isFalse(alone.args.includes("--agents"))
    assert.notInclude(alone.systemPrompt, LEARNING_BUILDER)
    const s = yield* learning.create({ project_id: project.id, name: "The language", model: " sonnet ", build_model: " claude-opus-5-5 " })
    eq(
      [s.build_model, (yield* tasks.get(threadOf(s))).model, (yield* learning.subject(s.id)).subject.build_model],
      ["claude-opus-5-5", "sonnet", "claude-opus-5-5"],
    )
    const launched = yield* claudeSpec(s)
    eq([flag(launched, "--model"), flag(launched, "--agents")], ["sonnet", yield* builderAgents("claude-opus-5-5")])
    assert.include(launched.systemPrompt, `another model than yours, claude-opus-5-5, which you have as the subagent \`${LEARNING_BUILDER}\``)
    is((yield* learning.update(s.id, { build_model: "opus" })).build_model, "opus")
    is(flag(yield* claudeSpec(s), "--agents"), yield* builderAgents("opus"))
    is((yield* learning.update(s.id, { build_model: " " })).build_model, null)
    const cleared = yield* claudeSpec(s)
    assert.isFalse(cleared.args.includes("--agents"))
    assert.notInclude(cleared.systemPrompt, LEARNING_BUILDER)
    yield* learning.update(s.id, { build_model: "opus" })
    is((yield* learning.update(s.id, { scope: "Charts" })).build_model, "opus")
    const rockets = yield* learning.create({ profile_id: me.id, name: "Rocket engines", build_model: "opus" })
    const sourced = yield* claudeSpec(rockets)
    is(flag(sourced, "--agents"), yield* builderAgents("opus", false))
    assert.notStrictEqual(yield* builderAgents("opus", false), yield* builderAgents("opus"))
    assert.include(sourced.systemPrompt, "have it survey the subject's sources")
  })
  test("runs its thread on the effort given, and has it read the other projects given (HE-138)", function* ({ learning, me, project, tasks }) {
    const projects = yield* Projects
    const shop = yield* projects.create({ profile_id: me.id, name: "Shop", key: "SH", repo_path: yield* gitRepo })
    const old = yield* projects.create({ profile_id: me.id, name: "Old", key: "OL", repo_path: yield* gitRepo })
    const you = yield* (yield* Profiles).create({ name: "you" })
    const theirs = yield* projects.create({ profile_id: you.id, name: "Theirs", key: "TH", repo_path: yield* gitRepo })
    const plain = yield* learning.create({ project_id: project.id, name: "How a chart runs" })
    eq([plain.projects, (yield* tasks.get(threadOf(plain))).effort], [[], null])
    const alone = yield* claudeSpec(plain)
    assert.isFalse(alone.args.includes("--effort"))
    assert.notInclude(alone.systemPrompt, "to read as well")
    const s = yield* learning.create({ profile_id: me.id, name: "Effect", effort: "high", projects: [old.id, shop.id, old.id] })
    eq([s.projects, (yield* tasks.get(threadOf(s))).effort], [[old.id, shop.id], "high"])
    const own = yield* learning.create({ project_id: project.id, name: "The language", projects: [project.id, shop.id] })
    eq((yield* learning.subject(own.id)).subject.projects, [shop.id])
    yield* projects.update(old.id, { archived: true })
    const launched = yield* claudeSpec(s)
    is(flag(launched, "--effort"), "high")
    assert.include(launched.args, shop.repo_path)
    assert.notInclude(launched.args, old.repo_path)
    const msg = `another project of the board to read as well, for where it is used or for examples of it:\n- Shop (key SH, id ${shop.id}, repository ${shop.repo_path}`
    assert.include(launched.systemPrompt, msg)
    const many = Array.from({ length: 9 }, (_, i) => ProjectId.make(`p${i}`))
    is(yield* tag(learning.create({ profile_id: me.id, name: "A", projects: [theirs.id] })), "Invalid")
    is(yield* tag(learning.create({ profile_id: me.id, name: "B", projects: [old.id] })), "Invalid")
    is(yield* tag(learning.create({ profile_id: me.id, name: "C", projects: [ProjectId.make("gone")] })), "ProjectNotFound")
    is(yield* tag(learning.create({ profile_id: me.id, name: "D", projects: many })), "Invalid")
  })
  test("keeps two subjects of a project apart: removing one leaves the other whole", function* ({ learning, project, repo }) {
    const [a, b] = [
      yield* learning.create({ project_id: project.id, name: "The language" }),
      yield* learning.create({ project_id: project.id, name: "How a chart runs" }),
    ]
    assert.notStrictEqual(a.task_id, b.task_id)
    const [oa, ob] = [yield* addObjective(a.id, "Read a chart"), yield* addObjective(b.id, "Follow a run")]
    eq([oa.number, ob.number], [1, 1])
    yield* ask(a.id, [oa.id], "read", "correct")
    yield* ask(b.id, [ob.id], "read", "correct")
    yield* ask(b.id, [ob.id], "pick", "wrong")
    const before = yield* learning.subject(b.id)
    const shaky = { new: 0, shaky: 1, solid: 0 }
    eq([before.questions.map((q) => q.number), (yield* learning.subject(a.id)).subject.levels, before.subject.levels], [[1, 2], shaky, shaky])
    yield* learning.remove(a.id, Actor.user)
    eq([yield* tag(learning.subject(a.id)), yield* (yield* TaskRepo).get(threadOf(a))], ["SubjectNotFound", null])
    eq([yield* repo.objectives([a.id]), yield* repo.questions([a.id])], [[], []])
    eq(yield* learning.subject(b.id), before)
    assert.isNotNull(yield* (yield* TaskRepo).get(threadOf(b)))
    eq(
      (yield* learning.subjects({ project: project.id })).map((s) => s.id),
      [b.id],
    )
    is((yield* learning.create({ project_id: project.id, name: "The language" })).name, "The language")
  })
})
