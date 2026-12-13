import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import type { Layer, Scope } from "effect"
import { quizCardOf } from "@huntaway/contracts"
import type { GuideFileRef, QuestionRequest, TaskId } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestMcp } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { agentOn, at, call, err, ok, task } from "../mcp/tools/tests/board.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { RunInput } from "../runs/RunInput.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { Guide } from "./Guide.ts"
import { Learning } from "./Learning.ts"
import { LearningRepo } from "./LearningRepo.ts"
import { NOT_A_LEARNING_THREAD } from "./Quiz.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const inc = (s: string, ...parts: ReadonlyArray<string>) => parts.forEach((p) => assert.include(s, p))
const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)
const tag = <A, E extends { readonly _tag: string }, R>(fx: Effect.Effect<A, E, R>) => die(Effect.map(Effect.flip(fx), (e) => e._tag))
const switchOn = die(Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })))

const write = (file: string, text: string) =>
  die(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      yield* fs.makeDirectory(file.slice(0, file.lastIndexOf("/")), { recursive: true })
      yield* fs.writeFileString(file, text)
    }),
  )
const read = (file: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.readFileString(file)).pipe(Effect.orElseSucceed(() => null))
const RUN = "export const run = () => {\n  return 1\n}\n"
const INDEX = "# The language\n\nA chart starts in its first state.\n\n```editor repo:src/run.ts lines=1-3\n```\n\n```answer\nThe first.\n```\n"
const taskOf = (id: TaskId) => Effect.flatMap(TaskRepo, (t) => Effect.map(t.get(id), (row) => row ?? assert.fail("no such task")))
const steerOf = (id: TaskId) => Effect.map(taskOf(id), (t) => t.steering.at(-1)?.text ?? "")
const cards = (thread: TaskId) =>
  die(
    Effect.flatMap(Threads, (t) =>
      Effect.map(t.stored(thread), (s) => s.requests.flatMap((r): ReadonlyArray<QuestionRequest> => (r.type === "question" ? [r] : []))),
    ),
  )
const publish = (agent: FakeAgent, pages?: ReadonlyArray<string>) => call(agent, "guide_publish", pages === undefined ? {} : { pages })

type Env = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
const makeCtx = Effect.gen(function* () {
  yield* switchOn
  const [guide, user, repo] = [yield* Guide, yield* die((yield* Profiles).create({ name: "me" })), yield* die(gitRepo)]
  yield* write(`${repo}/src/run.ts`, RUN)
  const project = yield* die((yield* Projects).create({ profile_id: user.id, name: "Roadbook", key: "RB", repo_path: repo }))
  const subject = yield* die((yield* Learning).create({ project_id: project.id, name: "The language", scope: "Read and write charts" }))
  const thread = subject.task_id ?? assert.fail("the subject has no thread")
  const [folder, me] = [(yield* DataDir).documents(thread), yield* fakeAgent({ task: thread })]
  const [pub, ans] = [(pages?: ReadonlyArray<string>) => publish(me, pages), (comment: string, answer: string) => call(me, "guide_answer", { comment, answer })]
  const [pages, comments] = [Effect.map(die(guide.get(subject.id)), (r) => r.pages), Effect.map(die(guide.get(subject.id)), (r) => r.comments)]
  const ask = (q: Parameters<typeof guide.ask>[1]) => die(guide.ask(subject.id, q))
  return { guide, project, subject, thread, repo, folder, me, pub, ans, pages, comments, ask }
})
const test = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () => Effect.flatMap(makeCtx, (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.provide(TestMcp())))

describe("a subject's guide", () => {
  test("is published from the thread's folder, once every page and editor checks out", function* ({ project, subject, folder, me, pub, pages }) {
    const ordinary = yield* agentOn(yield* task(project, "Elsewhere"))
    is(err(yield* publish(ordinary)), NOT_A_LEARNING_THREAD("guide_publish"))
    inc(err(yield* pub()), "There are no pages to publish")
    eq(yield* pages, [])
    yield* write(`${folder}/guide/index.md`, INDEX)
    const badPage = "# How it runs\n\n```editor repo:src/gone.ts\n```\n\n```editor repo:src/run.ts lines=2-40\n```\n\n```editor work:exercises/one.ts\n```\n"
    yield* write(`${folder}/guide/how-it-runs.md`, badPage)
    yield* write(`${folder}/guide/a page.md`, "# Not a page\n")
    const refused = err(yield* pub())
    inc(refused, "Not published. Fix these", "how-it-runs.md:3: repo:src/gone.ts isn't there")
    inc(refused, "how-it-runs.md:6: repo:src/run.ts has 4 lines, so lines=2-40 isn't in it", "how-it-runs.md:9: work:exercises/one.ts isn't there")
    eq(yield* pages, [], "nothing is published while a page is wrong")
    inc(err(yield* pub(["index", "missing"])), "guide/missing.md isn't there")
    yield* write(`${folder}/exercises/one.ts`, "export const one = 0\n")
    yield* write(`${folder}/guide/how-it-runs.md`, "# How it runs\n\n```editor repo:src/run.ts lines=2-3\n```\n\n```editor work:exercises/one.ts\n```\n")
    const published = ok(yield* pub())
    is(published["published"], 2)
    eq(published["pages"], [
      { page: "index", title: "The language", words: 15, editors: 1 },
      { page: "how-it-runs", title: "How it runs", words: 8, editors: 2 },
    ])
    const warnings = published["warnings"]
    assert.isTrue(Array.isArray(warnings) && warnings.length === 1 && String(warnings[0]).includes("guide/a page.md isn't published"), String(warnings))
    const first = yield* pages
    eq(
      first.map((p) => `${p.path}:${p.title}:${p.content.length > 0}`),
      ["index:The language:true", "how-it-runs:How it runs:true"],
    )
    assert.isNotNull((yield* (yield* Learning).subject(subject.id)).subject.guide_at)
    const brief = ok(yield* call(me, "learning_get", {}))
    eq(at(at(brief, "guide"), "pages"), [
      { page: "index", title: "The language" },
      { page: "how-it-runs", title: "How it runs" },
    ])
    eq(brief["guide_questions"], [])
    yield* write(`${folder}/guide/index.md`, `${INDEX}\nMore.\n`)
    is(ok(yield* pub(["how-it-runs", "index"]))["published"], 2)
    const second = yield* pages
    eq([second.map((p) => p.path), second[0]?.updated_at], [["how-it-runs", "index"], first[1]?.updated_at])
    ok(yield* pub(["index"]))
    eq(
      (yield* pages).map((p) => p.path),
      ["index"],
    )
  })
  test("gives its editors their files, and keeps what the user types as their own copy", function* ({ guide, subject, repo, folder }) {
    const file: GuideFileRef = { root: "repo", path: "src/run.ts" }
    const own = yield* die(guide.file(subject.id, file))
    eq([own.content, own.edited, own.language, own.uri], [RUN, false, "typescript", `file://${repo}/src/run.ts`])
    const mine = RUN.replace("1", "2")
    const saved = yield* die(guide.saveFile(subject.id, file, mine))
    eq([saved.content, saved.edited, yield* read(`${repo}/src/run.ts`), yield* read(`${folder}/edits/repo/src/run.ts`)], [mine, true, RUN, mine])
    is((yield* die(guide.file(subject.id, file))).content, mine)
    eq([(yield* die(guide.saveFile(subject.id, file, RUN))).edited, yield* read(`${folder}/edits/repo/src/run.ts`)], [false, null])
    yield* die(guide.saveFile(subject.id, file, mine))
    const reset = yield* die(guide.resetFile(subject.id, file))
    eq([reset.content, reset.edited], [RUN, false])
    yield* write(`${folder}/exercises/one.ts`, "export const one = 0\n")
    const work: GuideFileRef = { root: "work", path: "exercises/one.ts" }
    assert.isTrue((yield* die(guide.saveFile(subject.id, work, "export const one = 1\n"))).edited)
    eq([yield* read(`${folder}/exercises/one.ts`), yield* read(`${folder}/edits/work/exercises/one.ts`)], ["export const one = 0\n", "export const one = 1\n"])
    yield* write(`${repo}/../outside.txt`, "secret")
    yield* die((yield* FileSystem.FileSystem).symlink(`${repo}/../outside.txt`, `${repo}/src/link.txt`))
    for (const path of ["../outside.txt", "src/../../outside.txt", "/etc/passwd", ".git/config", "sub/.GIT/config", "src/link.txt", "src//run.ts"])
      is(yield* tag(guide.file(subject.id, { root: "repo", path })), "Invalid", path)
    yield* write(`${repo}/blob.bin`, "a\0b")
    is(yield* tag(guide.file(subject.id, { root: "repo", path: "src/none.ts" })), "NotFound")
    is(yield* tag(guide.saveFile(subject.id, { root: "repo", path: "src/none.ts" }, "x")), "NotFound")
    is(yield* tag(guide.file(subject.id, { root: "repo", path: "blob.bin" })), "Invalid")
  })
  test("takes a question on a passage to the subject's agent, whose answer shows under it", function* ({
    guide,
    subject,
    thread,
    folder,
    me,
    pub,
    ans,
    comments,
    ask,
  }) {
    yield* write(`${folder}/guide/index.md`, INDEX)
    ok(yield* pub())
    is(yield* tag(guide.ask(subject.id, { page: "none", text: "Why?" })), "Invalid")
    is(yield* tag(guide.ask(subject.id, { page: "index", text: "  " })), "Invalid")
    const asked = yield* ask({ page: "index", quote: "its first state", anchor: { before: "A chart starts in " }, text: "Why the first?" })
    eq([asked.number, asked.page, asked.quote, asked.anchor, asked.resolved], [1, "index", "its first state", { before: "A chart starts in " }, false])
    eq(
      asked.messages.map((m) => `${m.by}:${m.text}`),
      ["user:Why the first?"],
    )
    is(
      yield* steerOf(thread),
      "A question on the guide, C1, on the page `index`, about:\n\n> its first state\n\nWhy the first?\n\nAnswer with `guide_answer` (comment C1): your answer shows under that passage of the guide.",
    )
    eq(ok(yield* call(me, "learning_get", {}))["guide_questions"], [
      { id: "C1", page: "index", quote: "its first state", said: [{ by: "user", text: "Why the first?" }] },
    ])
    inc(err(yield* ans("C9", "x")), "The guide has no question C9 (waiting for an answer: C1)")
    inc(err(yield* ans("C1", " ")), "needs the answer")
    const answered = ok(yield* ans("c1", "Because `run` starts there (src/run.ts:1)."))
    eq([answered["comment"], answered["page"], answered["waiting"], answered["quiz"]], ["C1", "index", [], undefined])
    const [comment] = yield* comments
    eq(
      comment?.messages.map((m) => `${m.by}:${m.text}`),
      ["user:Why the first?", "agent:Because `run` starts there (src/run.ts:1)."],
    )
    eq(ok(yield* call(me, "learning_get", {}))["guide_questions"], [])
    yield* die(guide.saveFile(subject.id, { root: "repo", path: "src/run.ts" }, "export const run = () => 2\n"))
    const fileAnchor = { file: { root: "repo" as const, path: "src/run.ts" }, start: 2, end: 2 }
    const onFile = yield* ask({ page: "index", quote: "return 1", anchor: fileAnchor, text: "Check my work" })
    const told = yield* steerOf(thread)
    inc(told, "A question on the guide, C2, in the editor on `repo:src/run.ts`, line 2, on the page `index`, about:")
    inc(told, "Their own copy of the file, as they edited it, is `edits/repo/src/run.ts` in your folder.")
    assert.isTrue((yield* die(guide.resolve(asked.id, true))).resolved)
    const more = yield* die(guide.reply(asked.id, "And the last?"))
    eq([more.resolved, more.messages.length], [false, 3])
    const last = yield* steerOf(thread)
    assert.isTrue(last.startsWith("More on the guide, C1, on the page `index`, about:"), last)
    yield* die(guide.removeComment(onFile.id))
    eq([(yield* comments).map((c) => c.number), yield* tag(guide.reply(onFile.id, "x"))], [[1], "CommentNotFound"])
    is((yield* ask({ page: "index", text: "And this page?" })).number, 3)
    inc(err(yield* ans("C2", "Checked: it returns 2.")), "The guide has no question C2")
    eq(
      (yield* comments).map((c) => `${c.number}:${c.messages.length}`),
      ["1:3", "3:1"],
    )
  })
  test("keeps the questions of a page that is renamed or taken out, where their passages are now or on the first page", function* ({
    folder,
    pub,
    ans,
    comments,
    ask,
  }) {
    const RUNS = "# How it runs\n\nEvents move a chart from **state** to `state`.\n\n```editor repo:src/run.ts\n```\n"
    yield* write(`${folder}/guide/index.md`, "# The language\n\nA chart starts in its first state.\n")
    yield* write(`${folder}/guide/how-it-runs.md`, RUNS)
    ok(yield* pub(["index", "how-it-runs"]))
    yield* ask({ page: "how-it-runs", quote: "from state to state", anchor: { before: "Events move a chart " }, text: "Which states?" })
    yield* ask({ page: "how-it-runs", quote: "return 1", anchor: { file: { root: "repo", path: "src/run.ts" }, start: 2, end: 2 }, text: "Why 1?" })
    yield* ask({ page: "how-it-runs", quote: "words that are rewritten", text: "What does this mean?" })
    const placed = Effect.map(comments, (cs) => cs.map((c) => `${c.number}:${c.page}`))
    yield* die((yield* FileSystem.FileSystem).remove(`${folder}/guide/how-it-runs.md`))
    yield* write(`${folder}/guide/running.md`, RUNS)
    yield* write(`${folder}/guide/extra.md`, "# More\n\nNothing of the others.\n")
    eq(ok(yield* pub(["index", "extra", "running"]))["questions_moved"], [
      { comment: "C1", from: "how-it-runs", to: "running" },
      { comment: "C2", from: "how-it-runs", to: "running" },
      { comment: "C3", from: "how-it-runs", to: "index" },
    ])
    eq([yield* placed, ok(yield* pub(["index", "extra", "running"]))["questions_moved"]], [["1:running", "2:running", "3:index"], undefined])
    ok(yield* pub(["index"]))
    eq([yield* placed, ok(yield* ans("C1", "The chart's."))["page"]], [["1:index", "2:index", "3:index"], "index"])
  })
  test("opens a quiz question's card again once a question on the guide moved the conversation past it", function* ({
    guide,
    subject,
    thread,
    folder,
    me,
    pub,
    ans,
    comments,
    ask,
  }) {
    yield* write(`${folder}/guide/index.md`, INDEX)
    ok(yield* pub())
    ok(yield* call(me, "learning_set", { objectives: [{ id: "O1", text: "Say where a chart starts", kinds: ["read", "predict"] }] }))
    ok(yield* call(me, "quiz_ask", { objectives: ["O1"], kind: "read", prompt: "Where does it start?", expected: "The first state" }))
    const first = (yield* cards(thread))[0] ?? assert.fail("no card")
    yield* ask({ page: "index", quote: "first state", text: "What is a state?" })
    const steer = (yield* taskOf(thread)).steering.at(-1) ?? assert.fail("the question wasn't steered")
    eq([yield* (yield* RunInput).steered(yield* me.row, steer.id), (yield* me.row).attention], [true, null])
    inc(String(ok(yield* ans("C1", "One of the chart's places."))["quiz"]), "Q1 was waiting for the user's answer: its card is open again")
    is((yield* me.row).attention, "Q1 · read: Where does it start?")
    const all = yield* cards(thread)
    eq([all.length, all[0]?.resolution?.outcome], [2, "cancel"])
    const again = all[1] ?? assert.fail("no second card")
    eq([again.resolution, quizCardOf(again)?.number, quizCardOf(again)?.question_id], [undefined, 1, quizCardOf(first)?.question_id])
    const [q] = yield* (yield* LearningRepo).questions([subject.id])
    eq([q?.request_id, q?.mark, q?.answer], [again.id, null, null])
    yield* die(guide.reply((yield* comments)[0]?.id ?? assert.fail("no comment"), "Thanks"))
  })
  it.effect("of a subject of no project has its editors on its thread's own files: there is no repository (HE-135)", () =>
    Effect.gen(function* () {
      yield* switchOn
      const me = yield* die((yield* Profiles).create({ name: "me" }))
      const subject = yield* die((yield* Learning).create({ profile_id: me.id, name: "Rocket engines", scope: "The turbopump" }))
      const thread = subject.task_id ?? assert.fail("the subject has no thread")
      const folder = (yield* DataDir).documents(thread)
      const agent = yield* fakeAgent({ task: thread })
      const guide = yield* Guide
      yield* write(`${folder}/examples/pump.py`, "print(42)\n")
      yield* write(`${folder}/guide/index.md`, "# Rocket engines\n\n```editor repo:src/run.ts\n```\n\n```editor work:examples/pump.py\n```\n")
      inc(err(yield* publish(agent)), "index.md:3: the subject isn't a part of a project, so there is no repository for repo:src/run.ts")
      yield* write(`${folder}/guide/index.md`, "# Rocket engines\n\n```editor work:examples/pump.py\n```\n")
      is(ok(yield* publish(agent))["published"], 1)
      const file = yield* die(guide.file(subject.id, { root: "work", path: "examples/pump.py" }))
      eq([file.content, file.language, yield* tag(guide.file(subject.id, { root: "repo", path: "src/run.ts" }))], ["print(42)\n", "python", "Invalid"])
      is((yield* die(guide.ask(subject.id, { page: "index", quote: "Rocket engines", text: "Which cycle?" }))).number, 1)
      inc(yield* steerOf(thread), "A question on the guide, C1, on the page `index`")
    }).pipe(Effect.provide(TestMcp())),
  )
  test("is refused while the experiment is off", function* ({ guide, subject, pub, ans }) {
    yield* die(Effect.flatMap(HostSettings, (s) => s.update({ experiments: [] })))
    is(yield* tag(guide.get(subject.id)), "Unavailable")
    is(yield* tag(guide.file(subject.id, { root: "repo", path: "src/run.ts" })), "Unavailable")
    is(yield* tag(guide.ask(subject.id, { page: "index", text: "Why?" })), "Unavailable")
    inc(err(yield* pub()), "experiment")
    inc(err(yield* ans("C1", "x")), "experiment")
  })
})
