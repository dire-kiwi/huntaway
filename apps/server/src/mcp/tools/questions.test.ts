import { assert, describe, it } from "@effect/vitest"
import { Effect, Result } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId } from "@huntaway/contracts"
import { TestMcp } from "@huntaway/testing"
import { card, MAX_OPTIONS, Questions, replyText, SETTLED } from "../../permissions/Questions.ts"
import { Threads } from "../../threads/Threads.ts"
import { ASKED, ASKED_WITH_OPTIONS, FINISHED } from "./questions.ts"
import { agentOf, bound, deep, eq, inc, profile } from "./tests/board.ts"

const requests = (task: string) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(TaskId.make(task))),
    (s) => s.requests,
  )

describe("request_user_input and finish_work", () => {
  it("validates questions and formats user reply text", () => {
    assert.isTrue(Result.isFailure(card({ question: " " })))
    assert.isTrue(Result.isFailure(card({ question: "Which?", options: [{ label: " " }] })))
    deep(
      card({ question: "Which?", options: [{ label: "A" }, { label: " B ", description: " the second " }, { label: "C", description: "" }] }),
      Result.succeed({
        question: "Which?",
        options: [{ label: "A" }, { label: "B", description: "the second" }, { label: "C" }],
        multi_select: false,
        allow_other: true,
      }),
    )
    deep(
      card({ question: "Which?", options: [{ label: "A" }, { label: "A" }] }),
      Result.fail('request_user_input\'s options must have different labels ("A" is there twice)'),
    )
    deep(
      card({ question: "Which?", options: Array.from({ length: MAX_OPTIONS + 1 }, (_, i) => ({ label: String(i) })) }),
      Result.fail("request_user_input takes at most 9 options"),
    )
    deep(
      card({ question: "Which?", multi_select: true, allow_other: false }),
      Result.succeed({ question: "Which?", options: [], multi_select: true, allow_other: false }),
    )

    for (const [q, choices, text, expected] of [
      ["Which colour?", ["Red"], null, "> Which colour?\n\nRed"],
      ["Which?", ["C", "A"], "and D,\nwith E", "> Which?\n\n- C\n- A\n- and D,\n  with E"],
      ["What's the URL?", [], "https://example.com", "> What's the URL?\n\nhttps://example.com"],
      ["Two\nlines \n", ["x"], null, "> Two\n> lines\n\nx"],
    ] as const)
      eq(replyText(q, [...choices], text), expected)
  })

  it.effect("posts deduplicated cards, settles on reply, and gates finish_work", () =>
    Effect.gen(function* () {
      const me = yield* agentOf(yield* profile("personal"))
      const m = bound(me)
      const sql = yield* SqlClient.SqlClient
      const args = { question: "Which colour?", options: [{ label: "Red", description: "Bold" }, "Green"] }
      deep(yield* m.ok("request_user_input", args, "c1"), { ok: true, note: ASKED_WITH_OPTIONS })
      yield* sql`UPDATE mcp_calls SET status = 'executing' WHERE id = 'c1'`.pipe(Effect.orDie)
      yield* m.ok("request_user_input", args, "c1")
      const asked = yield* requests(me.run.task_id)
      eq(asked.length, 1)
      const [q] = asked
      deep([q?.type, q?.resolution, q?.metadata?.["call_id"], (yield* me.row).attention], ["question", undefined, "c1", "Which colour?"])
      assert.match(q?.id ?? "", /^legacy:\d+$/)
      deep(q?.type === "question" ? q.questions : null, [
        { id: "q", question: "Which colour?", options: [{ label: "Red", description: "Bold" }, { label: "Green" }], multi_select: false, allow_other: true },
      ])
      deep(yield* m.ok("request_user_input", { question: "What's the URL?" }), { ok: true, note: ASKED })
      eq(yield* m.err("request_user_input", { question: " " }), "request_user_input needs a question")
      inc(yield* m.err("request_user_input", { question: "Which?", options: Array.from({ length: 10 }, (_, i) => String(i)) }), "schema")
      inc(yield* m.err("request_user_input", { question: "Which?", multi_select: "yes" }), "schema")
      eq((yield* requests(me.run.task_id)).length, 2)

      const questions = yield* Questions
      yield* questions.settle(me.run.task_id, "replied")
      deep(
        (yield* requests(me.run.task_id)).map((r) => r.resolution),
        [
          { outcome: "cancel", message: SETTLED.replied },
          { outcome: "cancel", message: SETTLED.replied },
        ],
      )
      yield* questions.settle(me.run.task_id, "replaced")
      eq((yield* requests(me.run.task_id)).filter((r) => r.resolution?.message === SETTLED.replaced).length, 0)

      assert.isFalse((yield* me.row).finished)
      yield* sql`UPDATE tasks SET permission_mode = 'plan' WHERE id = ${me.run.task_id}`.pipe(Effect.orDie)
      inc(yield* m.err("finish_work", {}), "isn't available in plan mode")
      yield* m.ok("request_user_input", { question: "Which?" })
      yield* sql`UPDATE tasks SET permission_mode = NULL, kind = 'review' WHERE id = ${me.run.task_id}`.pipe(Effect.orDie)
      inc(yield* m.err("finish_work", {}), "isn't available to reviewers")
      yield* m.ok("request_user_input", { question: "Which?" })
      assert.isFalse((yield* me.row).finished)

      yield* sql`UPDATE tasks SET kind = 'task' WHERE id = ${me.run.task_id}`.pipe(Effect.orDie)
      deep(yield* m.ok("finish_work", {}), { ok: true, note: FINISHED })
      assert.isTrue((yield* me.row).finished)
      inc(yield* m.err("finish_work", { done: true }), 'finish_work has no argument "done"')
    }).pipe(Effect.provide(TestMcp())),
  )
})
