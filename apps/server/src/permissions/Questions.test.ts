import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { Task, TaskId } from "@huntaway/contracts"
import { TestBoard, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { agentOf, call, ok, profile } from "../mcp/tools/tests/board.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { Questions, SETTLED } from "./Questions.ts"
import type { Answer } from "./Questions.ts"
import { UserMessages } from "./UserMessages.ts"

type McpEnv = Layer.Success<ReturnType<typeof TestMcp>>
const is = <T>(a: T, b: T) => assert.strictEqual(a, b)
const eq = <T>(a: T, b: T) => assert.deepStrictEqual(a, b)
const requests = (task: TaskId) => Effect.flatMap(Threads, (threads) => Effect.map(threads.stored(task), (s) => s.requests))
const ask = (agent: FakeAgent, args: Readonly<Record<string, unknown>>) =>
  Effect.gen(function* () {
    ok(yield* call(agent, "request_user_input", args))
    return (yield* requests(agent.run.task_id)).at(-1)?.id ?? ""
  })
const answer = (task: TaskId, id: string, choices: ReadonlyArray<string>, text: string | null) =>
  Effect.flatMap(Questions, (questions) => questions.answer(task, id, { choices, text } satisfies Answer))
const failure = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(effect), (e) => e._tag)
const sent = (t: Task, text: string) => t.steering.some((s) => s.text === text) || t.queued_message === text
const mkAgent = (name = "personal") => Effect.flatMap(profile(name), agentOf).pipe(Effect.map((me) => ({ me, task: me.run.task_id })))
const noAgents = TestMcpOver().pipe(Layer.provideMerge(TestTools.layer), Layer.provideMerge(TestBoard({ noAgents: true })))
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, McpEnv>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.provide(TestMcp())))
const testWith = <R, EL>(name: string, layer: Layer.Layer<R, EL>, f: () => Generator<Effect.Effect<unknown, object | string, R>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.provide(layer)))

describe("Questions.answer", () => {
  test("a question with options is answered from its card, once", function* () {
    const { me, task } = yield* mkAgent()
    const id = yield* ask(me, { question: "Which colour?", options: [{ label: "Red", description: "Bold" }, { label: "Green" }] })
    for (const [choices, text] of [
      [["Blue"], null],
      [["Red", "Green"], null],
      [["Red"], "and blue"],
      [[], "  "],
    ] as const) {
      is(yield* failure(answer(task, id, choices, text)), "AnswerInvalid")
    }
    const other = yield* mkAgent("work")
    is(yield* failure(answer(other.task, id, ["Red"], null)), "QuestionNotFound")
    is(yield* failure(answer(task, "legacy:999999", ["Red"], null)), "QuestionNotFound")
    assert.isTrue(sent(yield* answer(task, id, ["Red"], null), "> Which colour?\n\nRed"), "the answer is sent")
    eq((yield* requests(task))[0]?.resolution, { outcome: "answer", answers: { q: ["Red"] } })
    is(yield* failure(answer(task, id, ["Green"], null)), "QuestionClosed")
  })

  test("several answers, or one's own; and an answer settles the others", function* () {
    const { me, task } = yield* mkAgent()
    let id = yield* ask(me, { question: "Which?", options: ["A", "B", "C"], multi_select: true })
    assert.isTrue(sent(yield* answer(task, id, ["C", "A", "A"], "and D,\nwith E"), "> Which?\n\n- C\n- A\n- and D,\n  with E"))
    id = yield* ask(me, { question: "Pick one", options: ["X"], allow_other: false })
    is(yield* failure(answer(task, id, [], "Y")), "AnswerInvalid")
    id = yield* ask(me, { question: "What's the URL?" })
    assert.isTrue(sent(yield* answer(task, id, [], "https://example.com"), "> What's the URL?\n\nhttps://example.com"))
    eq(
      (yield* requests(task)).map((r) => (r.resolution?.outcome === "answer" ? "answered" : r.resolution?.message)),
      ["answered", SETTLED.replied, "answered"],
    )
  })

  testWith("stays answerable until its answer is sent", noAgents, function* () {
    const { me, task } = yield* mkAgent()
    const id = yield* ask(me, { question: "Which?", options: ["A", "B"] })
    yield* (yield* RunRepo).end(me.run.id, Timestamp.make("2026-11-12T00:00:00.000Z"))
    eq(
      [yield* failure(answer(task, id, ["A"], null)), (yield* requests(task))[0]?.resolution, yield* failure(answer(task, id, ["B"], null))],
      ["SendRefused", undefined, "SendRefused"],
    )
  })

  test("a question the conversation has moved past isn't answered", function* () {
    const { me, task } = yield* mkAgent()
    const id = yield* ask(me, { question: "Which?", options: ["A", "B"] })
    yield* (yield* Threads).userMessage(task, "Merge it", { auto: true })
    eq([yield* failure(answer(task, id, ["A"], null)), (yield* requests(task))[0]?.resolution], ["QuestionClosed", undefined])
  })

  testWith(
    "an /output-style alone leaves its questions open; one with a message after it settles them",
    UserMessages.layer.pipe(Layer.provideMerge(TestMcp())),
    function* () {
      const { me, task } = yield* mkAgent()
      yield* ask(me, { question: "Which?", options: ["A", "B"] })
      const messages = yield* UserMessages
      yield* messages.send(task, "/output-style Explanatory")
      assert.isUndefined((yield* requests(task))[0]?.resolution)
      yield* messages.send(task, "/output-style Explanatory\n\nuse A")
      is((yield* requests(task))[0]?.resolution?.message, SETTLED.replied)
    },
  )

  test("a reply in the thread settles its questions, which can't be answered after", function* () {
    const { me, task } = yield* mkAgent()
    const id = yield* ask(me, { question: "Which?", options: ["A", "B"] })
    yield* (yield* Questions).settle(task, "replied")
    eq([(yield* requests(task))[0]?.resolution?.message, yield* failure(answer(task, id, ["A"], null))], [SETTLED.replied, "QuestionClosed"])
  })
})
