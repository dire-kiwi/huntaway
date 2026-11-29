import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { quizCardOf } from "@huntaway/contracts"
import type { GuideFileRef, LearningSubject, QuestionRequest, TaskId } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestMcp } from "@huntaway/testing"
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

// A subject's guide on the board (HE-137): published from its thread's folder with `guide_publish`, its files read and
// the user's copies kept apart, and the questions asked on it, which its agent answers with `guide_answer`.

const switchOn = Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })).pipe(Effect.orDie)

const write = (file: string, text: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    yield* fs.makeDirectory(file.slice(0, file.lastIndexOf("/")), { recursive: true })
    yield* fs.writeFileString(file, text)
  }).pipe(Effect.orDie)

const read = (file: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.readFileString(file)).pipe(Effect.orElseSucceed(() => null))

const RUN = "export const run = () => {\n  return 1\n}\n"

/** A project on a repository with a file, and a subject of it with its thread and that thread's folder. */
const board = Effect.gen(function* () {
  const me = yield* (yield* Profiles).create({ name: "me" })
  const repo = yield* gitRepo
  yield* write(`${repo}/src/run.ts`, RUN)
  const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: repo })
  const subject = yield* (yield* Learning).create({ project_id: project.id, name: "The language", scope: "Read and write charts" })
  const thread = subject.task_id ?? assert.fail("the subject has no thread")
  const folder = (yield* DataDir).documents(thread)
  return { me, project, subject, thread, repo, folder }
}).pipe(Effect.orDie)

const taskOf = (id: TaskId) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (tasks) => tasks.get(id)),
    (t) => t ?? assert.fail("no such task"),
  )

const INDEX = "# The language\n\nA chart starts in its first state.\n\n```editor repo:src/run.ts lines=1-3\n```\n\n```answer\nThe first.\n```\n"

const pagesOf = (s: LearningSubject) => Effect.map(Effect.flatMap(Guide, (g) => g.get(s.id)).pipe(Effect.orDie), (g) => g.pages)

const cards = (thread: TaskId) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(thread)),
    (s) => s.requests.flatMap((r): ReadonlyArray<QuestionRequest> => (r.type === "question" ? [r] : [])),
  ).pipe(Effect.orDie)

describe("a subject's guide", () => {
  it.effect("is published from the thread's folder, once every page and editor checks out", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { project, subject, thread, folder } = yield* board
      const me = yield* fakeAgent({ task: thread })
      // Only its own thread publishes it.
      const ordinary = yield* agentOn(yield* task(project, "Elsewhere"))
      assert.strictEqual(err(yield* call(ordinary, "guide_publish", {})), NOT_A_LEARNING_THREAD("guide_publish"))
      assert.include(err(yield* call(me, "guide_publish", {})), "There are no pages to publish")
      assert.deepStrictEqual(yield* pagesOf(subject), [])

      yield* write(`${folder}/guide/index.md`, INDEX)
      yield* write(
        `${folder}/guide/how-it-runs.md`,
        "# How it runs\n\n```editor repo:src/gone.ts\n```\n\n```editor repo:src/run.ts lines=2-40\n```\n\n```editor work:exercises/one.ts\n```\n",
      )
      yield* write(`${folder}/guide/a page.md`, "# Not a page\n")
      const refused = err(yield* call(me, "guide_publish", {}))
      assert.include(refused, "Not published. Fix these")
      assert.include(refused, "how-it-runs.md:3: repo:src/gone.ts isn't there")
      assert.include(refused, "how-it-runs.md:6: repo:src/run.ts has 4 lines, so lines=2-40 isn't in it")
      assert.include(refused, "how-it-runs.md:9: work:exercises/one.ts isn't there")
      assert.deepStrictEqual(yield* pagesOf(subject), [], "nothing is published while a page is wrong")
      assert.include(err(yield* call(me, "guide_publish", { pages: ["index", "missing"] })), "guide/missing.md isn't there")

      // Fixed: the exercise's starter written, the editors pointed at what is there.
      yield* write(`${folder}/exercises/one.ts`, "export const one = 0\n")
      yield* write(`${folder}/guide/how-it-runs.md`, "# How it runs\n\n```editor repo:src/run.ts lines=2-3\n```\n\n```editor work:exercises/one.ts\n```\n")
      const published = ok(yield* call(me, "guide_publish", {}))
      assert.strictEqual(published["published"], 2)
      assert.deepStrictEqual(published["pages"], [
        { page: "index", title: "The language", words: 15, editors: 1 },
        { page: "how-it-runs", title: "How it runs", words: 8, editors: 2 },
      ])
      const warnings = published["warnings"]
      assert.isTrue(Array.isArray(warnings) && warnings.length === 1 && String(warnings[0]).includes("guide/a page.md isn't published"), String(warnings))
      const first = yield* pagesOf(subject)
      assert.deepStrictEqual(
        first.map((p) => [p.path, p.title, p.content.length > 0]),
        [
          ["index", "The language", true],
          ["how-it-runs", "How it runs", true],
        ],
      )
      const subjectNow = (yield* (yield* Learning).subject(subject.id)).subject
      assert.isNotNull(subjectNow.guide_at)
      // The record says what the guide has.
      const brief = ok(yield* call(me, "learning_get", {}))
      assert.deepStrictEqual(at(at(brief, "guide"), "pages"), [
        { page: "index", title: "The language" },
        { page: "how-it-runs", title: "How it runs" },
      ])
      assert.deepStrictEqual(brief["guide_questions"], [])

      // Published again in another order, one page changed: only it is new, and a page left out goes.
      yield* write(`${folder}/guide/index.md`, `${INDEX}\nMore.\n`)
      const again = ok(yield* call(me, "guide_publish", { pages: ["how-it-runs", "index"] }))
      assert.strictEqual(again["published"], 2)
      const second = yield* pagesOf(subject)
      assert.deepStrictEqual(
        second.map((p) => p.path),
        ["how-it-runs", "index"],
      )
      assert.strictEqual(second[0]?.updated_at, first[1]?.updated_at, "an unchanged page keeps its time")
      ok(yield* call(me, "guide_publish", { pages: ["index"] }))
      assert.deepStrictEqual(
        (yield* pagesOf(subject)).map((p) => p.path),
        ["index"],
      )
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("gives its editors their files, and keeps what the user types as their own copy", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject, repo, folder } = yield* board
      const guide = yield* Guide
      const file: GuideFileRef = { root: "repo", path: "src/run.ts" }
      const own = yield* guide.file(subject.id, file).pipe(Effect.orDie)
      assert.deepStrictEqual([own.content, own.edited, own.language, own.uri], [RUN, false, "typescript", `file://${repo}/src/run.ts`])

      // Typed in: kept in the thread's folder, and the repository's file is as it was.
      const mine = RUN.replace("1", "2")
      const saved = yield* guide.saveFile(subject.id, file, mine).pipe(Effect.orDie)
      assert.deepStrictEqual([saved.content, saved.edited], [mine, true])
      assert.strictEqual(yield* read(`${repo}/src/run.ts`), RUN)
      assert.strictEqual(yield* read(`${folder}/edits/repo/src/run.ts`), mine)
      assert.deepStrictEqual([(yield* guide.file(subject.id, file).pipe(Effect.orDie)).content, true], [mine, true])
      // Typed back to what the file says: no copy is needed.
      assert.isFalse((yield* guide.saveFile(subject.id, file, RUN).pipe(Effect.orDie)).edited)
      assert.isNull(yield* read(`${folder}/edits/repo/src/run.ts`))
      yield* guide.saveFile(subject.id, file, mine).pipe(Effect.orDie)
      const reset = yield* guide.resetFile(subject.id, file).pipe(Effect.orDie)
      assert.deepStrictEqual([reset.content, reset.edited], [RUN, false])

      // A file of the thread's folder is read and edited the same way, and stays as its agent wrote it.
      yield* write(`${folder}/exercises/one.ts`, "export const one = 0\n")
      const work: GuideFileRef = { root: "work", path: "exercises/one.ts" }
      assert.isTrue((yield* guide.saveFile(subject.id, work, "export const one = 1\n").pipe(Effect.orDie)).edited)
      assert.strictEqual(yield* read(`${folder}/exercises/one.ts`), "export const one = 0\n")
      assert.strictEqual(yield* read(`${folder}/edits/work/exercises/one.ts`), "export const one = 1\n")

      // Nothing outside its root, by a path or by a link, nor the repository's .git.
      const fs = yield* FileSystem.FileSystem
      yield* write(`${repo}/../outside.txt`, "secret")
      yield* fs.symlink(`${repo}/../outside.txt`, `${repo}/src/link.txt`).pipe(Effect.orDie)
      for (const path of ["../outside.txt", "src/../../outside.txt", "/etc/passwd", ".git/config", "sub/.GIT/config", "src/link.txt", "src//run.ts"]) {
        const failed = yield* Effect.flip(guide.file(subject.id, { root: "repo", path }))
        assert.strictEqual(failed._tag, "Invalid", path)
      }
      assert.strictEqual((yield* Effect.flip(guide.file(subject.id, { root: "repo", path: "src/none.ts" })))._tag, "NotFound")
      assert.strictEqual((yield* Effect.flip(guide.saveFile(subject.id, { root: "repo", path: "src/none.ts" }, "x")))._tag, "NotFound")
      yield* write(`${repo}/blob.bin`, "a\0b")
      assert.strictEqual((yield* Effect.flip(guide.file(subject.id, { root: "repo", path: "blob.bin" })))._tag, "Invalid")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("takes a question on a passage to the subject's agent, whose answer shows under it", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject, thread, folder } = yield* board
      const guide = yield* Guide
      const me = yield* fakeAgent({ task: thread })
      yield* write(`${folder}/guide/index.md`, INDEX)
      ok(yield* call(me, "guide_publish", {}))

      assert.strictEqual((yield* Effect.flip(guide.ask(subject.id, { page: "none", text: "Why?" })))._tag, "Invalid")
      assert.strictEqual((yield* Effect.flip(guide.ask(subject.id, { page: "index", text: "  " })))._tag, "Invalid")
      const asked = yield* guide
        .ask(subject.id, { page: "index", quote: "its first state", anchor: { before: "A chart starts in " }, text: "Why the first?" })
        .pipe(Effect.orDie)
      assert.deepStrictEqual(
        [asked.number, asked.page, asked.quote, asked.anchor, asked.resolved],
        [1, "index", "its first state", { before: "A chart starts in " }, false],
      )
      assert.deepStrictEqual(
        asked.messages.map((m) => [m.by, m.text]),
        [["user", "Why the first?"]],
      )
      // Its agent is sent it as the user's message (steered into its run), and the record lists it as waiting.
      const sent = (yield* taskOf(thread)).steering.at(-1)?.text ?? ""
      assert.strictEqual(
        sent,
        "A question on the guide, C1, on the page `index`, about:\n\n> its first state\n\nWhy the first?\n\n" +
          "Answer with `guide_answer` (comment C1): your answer shows under that passage of the guide.",
      )
      assert.deepStrictEqual(ok(yield* call(me, "learning_get", {}))["guide_questions"], [
        { id: "C1", page: "index", quote: "its first state", said: [{ by: "user", text: "Why the first?" }] },
      ])

      assert.include(err(yield* call(me, "guide_answer", { comment: "C9", answer: "x" })), "The guide has no question C9 (waiting for an answer: C1)")
      assert.include(err(yield* call(me, "guide_answer", { comment: "C1", answer: " " })), "needs the answer")
      const answered = ok(yield* call(me, "guide_answer", { comment: "c1", answer: "Because `run` starts there (src/run.ts:1)." }))
      assert.deepStrictEqual([answered["comment"], answered["page"], answered["waiting"], answered["quiz"]], ["C1", "index", [], undefined])
      const [comment] = (yield* guide.get(subject.id).pipe(Effect.orDie)).comments
      assert.deepStrictEqual(
        comment?.messages.map((m) => [m.by, m.text]),
        [
          ["user", "Why the first?"],
          ["agent", "Because `run` starts there (src/run.ts:1)."],
        ],
      )
      assert.deepStrictEqual(ok(yield* call(me, "learning_get", {}))["guide_questions"], [])

      // On an editor's lines, of a file the user edited: the agent is told where their copy is.
      yield* guide.saveFile(subject.id, { root: "repo", path: "src/run.ts" }, "export const run = () => 2\n").pipe(Effect.orDie)
      const onFile = yield* guide
        .ask(subject.id, { page: "index", quote: "return 1", anchor: { file: { root: "repo", path: "src/run.ts" }, start: 2, end: 2 }, text: "Check my work" })
        .pipe(Effect.orDie)
      const told = (yield* taskOf(thread)).steering.at(-1)?.text ?? ""
      assert.include(told, "A question on the guide, C2, in the editor on `repo:src/run.ts`, line 2, on the page `index`, about:")
      assert.include(told, "Their own copy of the file, as they edited it, is `edits/repo/src/run.ts` in your folder.")

      // Resolved, said more under (which opens it again and asks again), and removed.
      assert.isTrue((yield* guide.resolve(asked.id, true).pipe(Effect.orDie)).resolved)
      const more = yield* guide.reply(asked.id, "And the last?").pipe(Effect.orDie)
      assert.deepStrictEqual([more.resolved, more.messages.length], [false, 3])
      const last = (yield* taskOf(thread)).steering.at(-1)?.text ?? ""
      assert.isTrue(last.startsWith("More on the guide, C1, on the page `index`, about:"), last)
      yield* guide.removeComment(onFile.id).pipe(Effect.orDie)
      assert.deepStrictEqual(
        (yield* guide.get(subject.id).pipe(Effect.orDie)).comments.map((c) => c.number),
        [1],
      )
      assert.strictEqual((yield* Effect.flip(guide.reply(onFile.id, "x")))._tag, "CommentNotFound")
      // A deleted question's number isn't given again: an answer the agent gives it later lands under no other.
      const next = yield* guide.ask(subject.id, { page: "index", text: "And this page?" }).pipe(Effect.orDie)
      assert.strictEqual(next.number, 3)
      assert.include(err(yield* call(me, "guide_answer", { comment: "C2", answer: "Checked: it returns 2." })), "The guide has no question C2")
      assert.deepStrictEqual(
        (yield* guide.get(subject.id).pipe(Effect.orDie)).comments.map((c) => [c.number, c.messages.length]),
        [
          [1, 3],
          [3, 1],
        ],
      )
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("keeps the questions of a page that is renamed or taken out, where their passages are now or on the first page", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject, thread, folder } = yield* board
      const guide = yield* Guide
      const fs = yield* FileSystem.FileSystem
      const me = yield* fakeAgent({ task: thread })
      const RUNS = "# How it runs\n\nEvents move a chart from **state** to `state`.\n\n```editor repo:src/run.ts\n```\n"
      yield* write(`${folder}/guide/index.md`, "# The language\n\nA chart starts in its first state.\n")
      yield* write(`${folder}/guide/how-it-runs.md`, RUNS)
      ok(yield* call(me, "guide_publish", { pages: ["index", "how-it-runs"] }))
      const ask = (question: Parameters<typeof guide.ask>[1]) => guide.ask(subject.id, question).pipe(Effect.orDie)
      // On a passage (as the page shows it, without its Markdown), in its editor, and on a passage that will go.
      yield* ask({ page: "how-it-runs", quote: "from state to state", anchor: { before: "Events move a chart " }, text: "Which states?" })
      yield* ask({ page: "how-it-runs", quote: "return 1", anchor: { file: { root: "repo", path: "src/run.ts" }, start: 2, end: 2 }, text: "Why 1?" })
      yield* ask({ page: "how-it-runs", quote: "words that are rewritten", text: "What does this mean?" })
      const placed = Effect.map(guide.get(subject.id).pipe(Effect.orDie), (g) => g.comments.map((c) => [c.number, c.page]))

      // The page renamed, with another before it: its questions follow their passage and their editor; the one whose
      // passage is nowhere goes to the first page. The agent is told which moved.
      yield* fs.remove(`${folder}/guide/how-it-runs.md`).pipe(Effect.orDie)
      yield* write(`${folder}/guide/running.md`, RUNS)
      yield* write(`${folder}/guide/extra.md`, "# More\n\nNothing of the others.\n")
      const renamed = ok(yield* call(me, "guide_publish", { pages: ["index", "extra", "running"] }))
      assert.deepStrictEqual(renamed["questions_moved"], [
        { comment: "C1", from: "how-it-runs", to: "running" },
        { comment: "C2", from: "how-it-runs", to: "running" },
        { comment: "C3", from: "how-it-runs", to: "index" },
      ])
      assert.deepStrictEqual(yield* placed, [
        [1, "running"],
        [2, "running"],
        [3, "index"],
      ])
      // Published again as it is: nothing moves, and nothing is said of it.
      assert.isUndefined(ok(yield* call(me, "guide_publish", { pages: ["index", "extra", "running"] }))["questions_moved"])
      // The page left out: its questions are on the first page, still to be read, answered and resolved.
      ok(yield* call(me, "guide_publish", { pages: ["index"] }))
      assert.deepStrictEqual(yield* placed, [
        [1, "index"],
        [2, "index"],
        [3, "index"],
      ])
      assert.strictEqual(ok(yield* call(me, "guide_answer", { comment: "C1", answer: "The chart's." }))["page"], "index")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("opens a quiz question's card again once a question on the guide moved the conversation past it", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject, thread, folder } = yield* board
      const guide = yield* Guide
      const me = yield* fakeAgent({ task: thread })
      yield* write(`${folder}/guide/index.md`, INDEX)
      ok(yield* call(me, "guide_publish", {}))
      ok(yield* call(me, "learning_set", { objectives: [{ id: "O1", text: "Say where a chart starts", kinds: ["read", "predict"] }] }))
      ok(yield* call(me, "quiz_ask", { objectives: ["O1"], kind: "read", prompt: "Where does it start?", expected: "The first state" }))
      const [card] = yield* cards(thread)
      const first = card ?? assert.fail("no card")

      // The user asks about the guide instead of answering: the agent takes the message in, which moves the
      // conversation past the card.
      yield* guide.ask(subject.id, { page: "index", quote: "first state", text: "What is a state?" }).pipe(Effect.orDie)
      const steer = (yield* taskOf(thread)).steering.at(-1) ?? assert.fail("the question wasn't steered")
      assert.isTrue(yield* (yield* RunInput).steered(yield* me.row, steer.id))
      assert.isNull((yield* me.row).attention)

      const answered = ok(yield* call(me, "guide_answer", { comment: "C1", answer: "One of the chart's places." }))
      assert.include(String(answered["quiz"]), "Q1 was waiting for the user's answer: its card is open again")
      assert.strictEqual((yield* me.row).attention, "Q1 · read: Where does it start?")
      const all = yield* cards(thread)
      assert.strictEqual(all.length, 2)
      assert.strictEqual(all[0]?.resolution?.outcome, "cancel")
      const again = all[1] ?? assert.fail("no second card")
      assert.isUndefined(again.resolution)
      assert.deepStrictEqual([quizCardOf(again)?.number, quizCardOf(again)?.question_id], [1, quizCardOf(first)?.question_id])
      const [q] = yield* (yield* LearningRepo).questions([subject.id])
      assert.deepStrictEqual([q?.request_id, q?.mark, q?.answer], [again.id, null, null])
      // A second answer finds the card open, and opens no third.
      yield* guide.reply((yield* guide.get(subject.id).pipe(Effect.orDie)).comments[0]?.id ?? assert.fail("no comment"), "Thanks").pipe(Effect.orDie)
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("of a subject of no project has its editors on its thread's own files: there is no repository (HE-135)", () =>
    Effect.gen(function* () {
      yield* switchOn
      const me = yield* (yield* Profiles).create({ name: "me" }).pipe(Effect.orDie)
      const subject = yield* (yield* Learning).create({ profile_id: me.id, name: "Rocket engines", scope: "The turbopump" }).pipe(Effect.orDie)
      const thread = subject.task_id ?? assert.fail("the subject has no thread")
      const folder = (yield* DataDir).documents(thread)
      const agent = yield* fakeAgent({ task: thread })
      const guide = yield* Guide
      yield* write(`${folder}/examples/pump.py`, "print(42)\n")
      yield* write(`${folder}/guide/index.md`, "# Rocket engines\n\n```editor repo:src/run.ts\n```\n\n```editor work:examples/pump.py\n```\n")
      // A file of a repository it hasn't is refused, with where an editor's file is instead.
      const refused = err(yield* call(agent, "guide_publish", {}))
      assert.include(refused, "index.md:3: the subject isn't a part of a project, so there is no repository for repo:src/run.ts")
      yield* write(`${folder}/guide/index.md`, "# Rocket engines\n\n```editor work:examples/pump.py\n```\n")
      assert.strictEqual(ok(yield* call(agent, "guide_publish", {}))["published"], 1)
      const file = yield* guide.file(subject.id, { root: "work", path: "examples/pump.py" }).pipe(Effect.orDie)
      assert.deepStrictEqual([file.content, file.language], ["print(42)\n", "python"])
      assert.strictEqual((yield* Effect.flip(guide.file(subject.id, { root: "repo", path: "src/run.ts" })))._tag, "Invalid")
      // A question on it goes to its thread as any subject's.
      const asked = yield* guide.ask(subject.id, { page: "index", quote: "Rocket engines", text: "Which cycle?" }).pipe(Effect.orDie)
      assert.strictEqual(asked.number, 1)
      assert.include((yield* taskOf(thread)).steering.at(-1)?.text ?? "", "A question on the guide, C1, on the page `index`")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("is refused while the experiment is off", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject, thread } = yield* board
      const me = yield* fakeAgent({ task: thread })
      yield* Effect.flatMap(HostSettings, (s) => s.update({ experiments: [] })).pipe(Effect.orDie)
      const guide = yield* Guide
      assert.strictEqual((yield* Effect.flip(guide.get(subject.id)))._tag, "Unavailable")
      assert.strictEqual((yield* Effect.flip(guide.file(subject.id, { root: "repo", path: "src/run.ts" })))._tag, "Unavailable")
      assert.strictEqual((yield* Effect.flip(guide.ask(subject.id, { page: "index", text: "Why?" })))._tag, "Unavailable")
      assert.include(err(yield* call(me, "guide_publish", {})), "experiment")
      assert.include(err(yield* call(me, "guide_answer", { comment: "C1", answer: "x" })), "experiment")
    }).pipe(Effect.provide(TestMcp())),
  )
})
