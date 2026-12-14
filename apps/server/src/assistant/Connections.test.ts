import { createServer } from "node:http"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import type { Profile, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent, TestMcp } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { agentOf, agentOn, call, err, ok, profile, project, task } from "../mcp/tools/tests/board.ts"
import { Questions, SETTLED } from "../permissions/Questions.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { Connections } from "./Connections.ts"
import * as CT from "./connectionText.ts"
import { Google } from "./Google.ts"
import { SCOPES } from "./googleText.ts"
import { CLIENT, creds, die, eq, googleConfig, inc, insertRoutine, is, setGoogleConfig, tag, writeMode } from "./tests/helpers.ts"

const stubGoogle = (p: Profile) =>
  Effect.gen(function* () {
    const dir = mkdtempSync(`${tmpdir()}/huntaway-connections-`)
    let asked = 0
    const server = createServer((req, res) => {
      asked += 1
      let body = ""
      req.on("data", (c: Buffer) => (body += c.toString()))
      req.on("end", () => {
        const good = new URLSearchParams(body).get("refresh_token") === "good"
        res.writeHead(good ? 200 : 400, { "content-type": "application/json" })
        res.end(good ? '{"access_token": "at", "expires_in": 3599}' : '{"error": "invalid_grant", "error_description": "Token has been expired or revoked."}')
      })
    })
    yield* Effect.callback<void>((resume) => void server.listen(0, "127.0.0.1", () => resume(Effect.void)))
    yield* Effect.addFinalizer(() => Effect.sync(() => server.close()))
    const a = server.address()
    const uri = `http://127.0.0.1:${typeof a === "object" && a !== null ? a.port : 0}/token`
    const config = yield* googleConfig(dir)
    return {
      asked: () => asked,
      server: Effect.gen(function* () {
        yield* (yield* Google).setup(p.id)
        yield* setGoogleConfig(config)
        yield* writeMode(`${dir}/client_secret.json`, CLIENT)
      }),
      signIn: (refresh: string) => writeMode(`${dir}/credentials/sam@example.com.json`, creds(refresh, SCOPES, uri)),
    }
  })

const requests = (t: TaskId) => Effect.flatMap(Threads, (threads) => Effect.map(threads.stored(t), (s) => s.requests))
const askGoogle = (agent: FakeAgent, id?: string) =>
  Effect.gen(function* () {
    const told = ok(yield* call(agent, "request_connection", { connection: "google", reason: "To find the flight confirmation in your mail" }, id))
    return { told, card: (yield* requests(agent.run.task_id)).at(-1)?.id ?? "" }
  })
const sent = (t: Task, text: string) => t.steering.some((s) => s.text === text) || t.queued_message === text
const taskOf = (id: TaskId) => Effect.flatMap(TaskRepo, (r) => r.get(id)).pipe(Effect.map((t) => t ?? assert.fail("no task")))

type Env = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
const makeCtx = Effect.all({ p: profile("personal"), connections: Connections }, { concurrency: 1 })
const test = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () => Effect.flatMap(makeCtx, (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.scoped, Effect.provide(TestMcp())))

describe("request_connection", () => {
  test("puts up a card for what's missing; Check again settles it once Google is connected, and the agent carries on", function* ({ p, connections }) {
    const google = yield* stubGoogle(p)
    const me = yield* agentOf(p)
    const thread = me.run.task_id
    const { told, card } = yield* askGoogle(me, "c1")
    eq([told["ok"], told["connected"], told["note"]], [true, false, CT.ASKED])
    inc(String(told["problem"]), "no Google server")
    yield* die((yield* SqlClient.SqlClient)`UPDATE mcp_calls SET status = 'executing' WHERE id = 'c1'`)
    ok(yield* call(me, "request_connection", { connection: "google", reason: "To find the flight confirmation in your mail" }, "c1"))
    const reqs = yield* requests(thread)
    const [asked] = reqs
    eq(
      [reqs.length, asked?.metadata?.["connection"], asked?.metadata?.["call_id"], asked?.resolution, (yield* me.row).attention],
      [1, "google", "c1", undefined, "Connect Google"],
    )
    is(asked?.metadata?.["reason"], "To find the flight confirmation in your mail")
    inc(String(asked?.metadata?.["problem"]), "no Google server")
    is(yield* tag((yield* Questions).answer(thread, card, { choices: ["Skip"] })), "QuestionNotFound")
    yield* google.server
    let now = yield* connections.check(thread, card)
    eq([now.connected, now.account], [false, null])
    inc(now.problem ?? "", "Not signed in to Google yet")
    yield* google.signIn("revoked")
    now = yield* connections.check(thread, card)
    eq([now.connected, (yield* requests(thread))[0]?.resolution], [false, undefined])
    inc(now.problem ?? "", "invalid_grant")
    yield* google.signIn("good")
    eq(yield* connections.check(thread, card), { connected: true, account: "sam@example.com", problem: null })
    eq((yield* requests(thread))[0]?.resolution, CT.connectedResolution("sam@example.com"))
    assert.isTrue(sent(yield* taskOf(thread), CT.connectedText("google", "sam@example.com")))
    eq([yield* tag(connections.check(thread, card)), yield* tag(connections.skip(thread, card))], ["QuestionClosed", "QuestionClosed"])
    const again = ok(yield* call(me, "request_connection", { connection: "google", reason: "To read today's mail" }))
    eq(
      [again, (yield* requests(thread)).length],
      [{ ok: true, connected: true, account: "sam@example.com", note: CT.alreadyConnected("google", "sam@example.com") }, 1],
    )
  })
  test("Skip carries on without it, a reply settles it, and the board notices a connection on its own", function* ({ p, connections }) {
    const google = yield* stubGoogle(p)
    const me = yield* agentOf(p)
    const thread = me.run.task_id
    let { card } = yield* askGoogle(me)
    const skipped = yield* connections.skip(thread, card)
    assert.isTrue(sent(skipped, CT.skippedText("google")))
    eq((yield* requests(thread)).at(-1)?.resolution, CT.skippedResolution)
    ;({ card } = yield* askGoogle(me))
    yield* (yield* Questions).settle(thread, "replied")
    eq(
      [(yield* requests(thread)).at(-1)?.resolution, yield* tag(connections.check(thread, card))],
      [{ outcome: "cancel", message: SETTLED.replied }, "QuestionClosed"],
    )
    ;({ card } = yield* askGoogle(me))
    is(yield* connections.sweep, 0)
    yield* google.server
    yield* google.signIn("good")
    is(yield* connections.sweep, 1)
    eq((yield* requests(thread)).at(-1)?.resolution, CT.connectedResolution("sam@example.com"))
    assert.isTrue(sent(yield* taskOf(thread), CT.connectedText("google", "sam@example.com")))
    eq([yield* connections.sweep, yield* tag(connections.check(thread, "legacy:999999"))], [0, "QuestionNotFound"])
    yield* google.signIn("revoked")
    yield* askGoogle(me)
    yield* (yield* Threads).userMessage(thread, "the daily check", { routine: true })
    yield* google.signIn("good")
    const before = google.asked()
    eq([yield* connections.sweep, (yield* requests(thread)).at(-1)?.resolution, yield* connections.sweep, google.asked()], [0, CT.movedOnResolution, 0, before])
  })
  test("is the assistant's and its routines'; a routine's run gets no card, and is told to report it", function* ({ p }) {
    const ha = yield* project(p, "huntaway", "HA")
    const a = yield* agentOf(p)
    const worker = yield* agentOn(yield* task(ha, "Worker"))
    inc(err(yield* call(worker, "request_connection", { connection: "google", reason: "x" })), "only available to the profile's assistant")
    inc(err(yield* call(a, "request_connection", { connection: "slack", reason: "x" })), "schema")
    is(err(yield* call(a, "request_connection", { connection: "google", reason: " " })), "request_connection needs a reason")
    const routine = yield* insertRoutine(p.id, a.run.task_id, "Inbox")
    const r = yield* fakeAgent({ task: routine })
    const threads = yield* Threads
    const runs = yield* RunRepo
    yield* runs.update(r.run.id, { write_no: yield* threads.userMessage(routine, "check the mail", { routine: true }) })
    const told = ok(yield* call(r, "request_connection", { connection: "google", reason: "To read the mail" }))
    eq([told["ok"], told["connected"], yield* requests(routine), (yield* r.row).attention], [false, false, [], null])
    is(told["note"], CT.unattended("google", typeof told["problem"] === "string" ? told["problem"] : null))
    inc(String(told["note"]), "say in your report")
    yield* runs.update(r.run.id, { write_no: yield* threads.userMessage(routine, "and now?", {}) })
    eq(
      [ok(yield* call(r, "request_connection", { connection: "google", reason: "To read the mail" }))["note"], (yield* requests(routine)).length],
      [CT.ASKED, 1],
    )
  })
})
