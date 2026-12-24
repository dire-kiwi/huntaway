import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Queue, Schema, Stream } from "effect"
import { Base64 } from "effect/encoding"
import { FetchHttpClient } from "effect/http"
import notes from "@huntaway/plugin/example/notes"
import { tempDir, TestPlatform } from "@huntaway/testing"
import { sidecar } from "./sidecar.ts"

const Line = Schema.fromJsonString(Schema.Unknown)
const profile = { id: "p", name: "Work" }
const task = { id: "t", key: "WEB-1", title: "Fix it", kind: "task", status: "todo", profile_id: "p", project_id: null }
const run = { run_id: "r", task, project: null, profile, review: false }
const session = { kind: "board", device_id: null, scopes: ["read", "operate"] }
const Listed = Schema.Struct({
  ready: Schema.Tuple([Schema.Struct({ info: Schema.Struct({ id: Schema.String, error: Schema.Null }), calls: Schema.Unknown, mcp: Schema.Unknown })]),
})
const Asked = Schema.Struct({ ask: Schema.Int, host: Schema.String })
const Page = Schema.Struct({ id: Schema.Int, ok: Schema.Struct({ html: Schema.String }) })

describe("the plugins' own process", () => {
  it.live("serves the server's requests, and asks it for what is the board's", () =>
    Effect.gen(function* () {
      const [to, from] = [yield* Queue.unbounded<string>(), yield* Queue.unbounded<string>()]
      const said = Effect.flatMap(Queue.take(from), Schema.decodeUnknownEffect(Line))
      const say = (value: unknown) => Effect.flatMap(Schema.encodeEffect(Line)(value), (line) => Queue.offer(to, line))
      const about = (id: number, more: object) => say({ id, plugin: "notes", ...more })
      const root = yield* tempDir
      const config = { root, database: `${root}/board.db`, host_id: "h", host_name: "Here", demo: true }
      yield* Effect.forkScoped(sidecar([notes], config, Stream.fromQueue(to), (line) => Effect.asVoid(Queue.offer(from, line))))

      const { ready } = yield* Effect.flatMap(said, Schema.decodeUnknownEffect(Listed))
      assert.deepStrictEqual([ready[0].info.id, ready[0].calls], ["notes", { delete: "operate" }])
      assert.include(yield* Schema.encodeEffect(Line)(ready[0].mcp), `"read_only":true`)

      yield* about(1, { do: "instructions", run })
      assert.deepStrictEqual(yield* said, { id: 1, ok: "Notes kept here are shown to the user on the board, under the profile Work." })
      yield* about(2, { do: "offers", run })
      assert.deepStrictEqual(yield* said, { id: 2, ok: ["add_note", "list_notes"] })

      yield* about(3, { do: "tool", run, tool: "add_note", args: { text: "Ship <it>" }, call_id: "c" })
      assert.deepStrictEqual(yield* said, { emit: { type: "plugin", plugin: "notes", topic: "notes", profile_id: "p", data: { id: 1 }, reload: true } })
      const asked = yield* Effect.flatMap(said, Schema.decodeUnknownEffect(Asked))
      assert.strictEqual(asked.host, "address")
      yield* say({ answer: asked.ask, ok: { public_url: "https://board.example/", port: 1 } })
      assert.deepStrictEqual(yield* said, { id: 3, ok: { id: 1, url: "https://board.example/notes/p" } })

      yield* about(4, { do: "page", slot: "task", path: "", query: {}, task_id: "t", session })
      const { ask } = yield* Effect.flatMap(said, Schema.decodeUnknownEffect(Asked))
      yield* say({ answer: ask, ok: task })
      assert.include((yield* Effect.flatMap(said, Schema.decodeUnknownEffect(Page))).ok.html, "Ship &lt;it&gt;")

      const route = { do: "route", method: "GET", url: "/plugins/notes/count", headers: { "x-huntaway-board": "1" }, body: "" }
      yield* about(5, { ...route, board: false })
      assert.include(yield* Schema.encodeEffect(Line)(yield* said), `"status":401`)
      yield* about(6, { ...route, board: true })
      assert.include(yield* Schema.encodeEffect(Line)(yield* said), Base64.encode(new TextEncoder().encode(`{"notes":1}`)))

      yield* about(7, { do: "tool", run, tool: "add_note", args: {}, call_id: "d" })
      const wrong = yield* Schema.encodeEffect(Line)(yield* said)
      assert.include(wrong, `{"id":7,"error":{"reason":"invalid","message":"add_note's arguments`)
      yield* about(8, { do: "call", method: "toString", payload: null, session })
      assert.deepStrictEqual(yield* said, { id: 8, error: { reason: "not_found", message: "there is no call notes.toString" } })
    }).pipe(Effect.scoped, Effect.provide(Layer.mergeAll(TestPlatform(), FetchHttpClient.layer))),
  )
})
