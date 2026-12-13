import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Result, Schema, Stream } from "effect"
import { ThreadSnapshot, Timestamp } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { decodeLine } from "../../agents/claude/lines.ts"
import { emptyState, translate } from "../../agents/claude/translate.ts"
import { TaskDocuments } from "../../docs/TaskDocuments.ts"
import { Db } from "../../platform/Db.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Threads } from "../../threads/Threads.ts"
import { RunOutput } from "../RunOutput.ts"
import { boardTest, claudeResult, encodeJson, output as feed } from "../tests/helpers.ts"
import { CHUNK_LINES, deferrable } from "./output.ts"

const isSnapshot = Schema.is(ThreadSnapshot)
const said = (uuid: string, text: string) => ({
  type: "assistant",
  session_id: "s1",
  uuid,
  parent_tool_use_id: null,
  message: { id: `m-${uuid}`, role: "assistant", content: [{ type: "text", text }] },
})
const reply = (model: string, uuid: string) => ({ ...said(uuid, "Hi"), message: { ...said(uuid, "Hi").message, model } })
const fallbackLine = {
  type: "system",
  subtype: "model_refusal_fallback",
  session_id: "s1",
  scope: "session",
  original_model: "claude-opus-5-5",
  fallback_model: "claude-opus-4-8",
  content: "Opus 4.8 is answering instead.",
}
const event = (e: unknown) => ({ type: "stream_event", session_id: "s1", parent_tool_use_id: null, event: e })
const result = claudeResult("success", 0.5)

const turn: ReadonlyArray<unknown> = [
  { type: "system", subtype: "init", session_id: "s1", model: "m", cwd: "/", tools: [] },
  said("u1", "Looking."),
  {
    type: "assistant",
    session_id: "s1",
    uuid: "u2",
    parent_tool_use_id: null,
    message: { id: "m-u2", role: "assistant", content: [{ type: "tool_use", id: "tu1", name: "Read", input: { file_path: "/x" } }] },
  },
  {
    type: "user",
    session_id: "s1",
    uuid: "u3",
    parent_tool_use_id: null,
    message: { role: "user", content: [{ type: "tool_result", tool_use_id: "tu1", content: "x" }] },
  },
  event({ type: "message_start", message: { id: "m-u4", role: "assistant", content: [] } }),
  event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Do" } }),
  "not json",
  said("u4", "Done."),
  result,
  said("u5", "One more thing."),
]

const feedChunk = (agent: FakeAgent, raw: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const handler = yield* RunOutput
    const lines = yield* Effect.forEach(raw, encodeJson, { concurrency: 1 })
    let end = (yield* agent.row).out_offset
    yield* agent.write(lines)
    const chunk = lines.map((line) => [line, (end += new TextEncoder().encode(`${line}\n`).length)] as const)
    yield* (handler.handleChunk ?? (() => Effect.void))(yield* agent.row, chunk)
    return chunk
  })

const outcome = (agent: FakeAgent) =>
  Effect.gen(function* () {
    const [stored, row, task] = [
      yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie),
      yield* agent.row,
      yield* (yield* TaskRepo).get(agent.run.task_id),
    ]
    return {
      items: stored.entries.map((e) => [e.item.type, "text" in e.item ? e.item.text : null, e.item.parent_id ?? null]),
      row: [row.between_turns, row.saw_result, row.agent_at, row.session_id, row.out_offset, row.cost_usd],
      task: [task?.session_id, task?.cost_usd],
      inputClosed: yield* agent.inputClosed,
    }
  })

describe("Claude output in chunks", () => {
  boardTest("lines read together are applied as they are one by one", function* () {
    assert.isDefined((yield* RunOutput).handleChunk)
    const [single, chunked] = [yield* fakeAgent(), yield* fakeAgent()]
    yield* feed(single, turn)
    yield* feedChunk(chunked, turn)
    const one = yield* outcome(single)
    assert.deepStrictEqual(yield* outcome(chunked), one)
    assert.isTrue(one.inputClosed)
    assert.deepStrictEqual(one.items.at(-1), ["assistant_message", "One more thing.", null])
  })

  boardTest("a reply streamed and then saved in the same chunk leaves no reply being written", function* () {
    const agent = yield* fakeAgent()
    yield* feedChunk(agent, [
      event({ type: "message_start", message: { id: "m-u1", role: "assistant", content: [] } }),
      event({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }),
      event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Hel" } }),
      event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "lo" } }),
      said("u1", "Hello"),
    ])
    const [snapshot] = yield* (yield* Threads).watch(agent.run.task_id, { limit: 10 }).pipe(Stream.take(1), Stream.runCollect)
    assert.isTrue(snapshot !== undefined && isSnapshot(snapshot))
    if (snapshot === undefined || !isSnapshot(snapshot)) return
    assert.deepStrictEqual([snapshot.items.map((i) => ("text" in i ? i.text : null)), snapshot.preview], [["Hello"], null])
  })

  boardTest("a chunk longer than a transaction's lines is applied whole, in order", function* () {
    const [agent, n] = [yield* fakeAgent(), CHUNK_LINES * 2 + 3]
    const chunk = yield* feedChunk(
      agent,
      Array.from({ length: n }, (_, i) => said(`u${i}`, `line ${i}`)),
    )
    const stored = yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie)
    assert.deepStrictEqual(
      stored.entries.map((e) => ("text" in e.item ? e.item.text : null)),
      Array.from({ length: n }, (_, i) => `line ${i}`),
    )
    const row = yield* agent.row
    assert.deepStrictEqual([row.out_offset, row.agent_at], [chunk.at(-1)?.[1], `u${n - 1}`])
  })

  boardTest("HE-59: a model fallback marks the task until the session's replies come from another model", function* () {
    const [agent, tasks] = [yield* fakeAgent(), yield* TaskRepo]
    const fallback = () => Effect.map(tasks.get(agent.run.task_id), (t) => t?.model_fallback ?? null)
    yield* feed(agent, [reply("claude-opus-5-5", "u1")])
    assert.isNull(yield* fallback())
    yield* feed(agent, [fallbackLine])
    const marked = yield* fallback()
    assert.deepStrictEqual(marked === null ? null : [marked.from, marked.to, marked.reason], ["claude-opus-5-5", "claude-opus-4-8", "refusal"])
    yield* feed(agent, [reply("claude-opus-4-8", "u2")])
    assert.isNotNull(yield* fallback())
    yield* feed(agent, [reply("claude-opus-5-5", "u3")])
    assert.isNull(yield* fallback())
  })

  boardTest("HE-107: a Code Mode session is recorded, and one Claude Code won't resume ends the conversation", function* () {
    const [agent, tasks] = [yield* fakeAgent(), yield* TaskRepo]
    yield* feed(agent, [{ type: "system", subtype: "init", session_id: "s1", tools: ["REPL", "Poll"] }])
    assert.isTrue((yield* agent.row).code_mode)
    yield* feed(agent, [result])
    assert.strictEqual((yield* tasks.get(agent.run.task_id))?.session_id, "s1")
    yield* feed(agent, [
      {
        ...claudeResult("error_during_execution"),
        duration_api_ms: 0,
        num_turns: 0,
        errors: ["Failed to resume session: This session was started in Code Mode (experimental), which isn't available because …, so it can't be resumed."],
      },
    ])
    assert.isNull((yield* tasks.get(agent.run.task_id))?.session_id)
    const stored = yield* (yield* Threads).stored(agent.run.task_id).pipe(Effect.orDie)
    assert.isTrue(stored.entries.some((e) => e.item.type === "notice" && e.item.level === "warning" && e.item.text.includes("start a new conversation")))
  })

  boardTest("HE-59: the same, read in one chunk", function* () {
    const agent = yield* fakeAgent()
    yield* feedChunk(agent, [reply("claude-opus-5-5", "u1"), fallbackLine, reply("claude-opus-4-8", "u2"), reply("claude-opus-4-8", "u3")])
    assert.strictEqual((yield* (yield* TaskRepo).get(agent.run.task_id))?.model_fallback?.to, "claude-opus-4-8")
    yield* feedChunk(agent, [reply("claude-opus-5-5", "u4")])
    assert.isNull((yield* (yield* TaskRepo).get(agent.run.task_id))?.model_fallback ?? null)
  })

  it.effect("HE-59: a reply from a model shares its chunk's transaction unless it takes a fallback mark off", () =>
    Effect.gen(function* () {
      const decoded = decodeLine(yield* encodeJson(reply("claude-opus-5-5", "u1")))
      assert.isTrue(Result.isSuccess(decoded))
      if (Result.isFailure(decoded)) return
      const line = decoded.success
      const made = translate(emptyState, line, { writeNo: 1, at: Timestamp.make("2026-11-19T00:00:00.000Z") })
      assert.isTrue(made.effects.some((e) => e._tag === "ModelAnswered"))
      const done = { awaitedBefore: null, effects: made.effects, turnEnded: false, turnStarted: false, kept: { awaited: null } }
      assert.deepStrictEqual([deferrable(line, { ...done, fallbackCleared: false }), deferrable(line, { ...done, fallbackCleared: true })], [true, false])
    }),
  )

  boardTest("HE-122: neither a tool's result nor the turn's end keeps the task's document file any more", function* () {
    const [documents, fs, agent, { sql }] = [yield* TaskDocuments, yield* FileSystem.FileSystem, yield* fakeAgent(), yield* Db]
    yield* sql`UPDATE tasks SET labels = '["plan"]' WHERE id = ${agent.run.task_id}`.pipe(Effect.orDie)
    yield* fs.makeDirectory(documents.folder(agent.run.task_id), { recursive: true }).pipe(Effect.orDie)
    yield* fs.writeFileString(`${documents.folder(agent.run.task_id)}/plan.html`, "<h1>Plan</h1>").pipe(Effect.orDie)
    const open = () => Effect.map(documents.get(agent.run.task_id).pipe(Effect.orDie), (d) => [d.content, d.versions.map((v) => v.open)])
    for (const batch of [turn.slice(0, 3), [turn[3]], [result]]) {
      yield* feed(agent, batch)
      assert.deepStrictEqual(yield* open(), [null, []])
    }
  })
})
