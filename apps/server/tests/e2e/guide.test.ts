import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option, Schema, Stream } from "effect"
import { FetchHttpClient, HttpClient } from "effect/http"
import { RpcClient } from "effect/rpc"
import { Socket } from "effect/socket"
import { awaitsAnswer, TaskChanged } from "@huntaway/contracts"
import type { LearningGuide, LearningSubjectDetail, SubjectId } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE, FAKE_LSP, gitRepo } from "@huntaway/testing"
import { CliRpcs, httpRpcClientLayer } from "../../src/cli/rpc.ts"
import { socketRpcClientLayer, startServer } from "./launch.ts"

// A subject's guide on a whole server (HE-137): the fake claude writes a guide in its thread's folder and publishes it
// (`fake-guide`, packages/testing/bin/fake-quiz.ts); its editors' files are read and the user's copy kept; a language
// server (the fake one, put where the board looks for the project's own) answers over its socket; and a question asked
// on a passage is answered by the agent under it, with the quiz question that was waiting open again after.

const isTask = Schema.is(TaskChanged)
const Json = Schema.fromJsonString(Schema.Unknown)
const text = (value: unknown): string => Option.getOrThrow(Schema.encodeOption(Json)(value))
const parse = (frame: string): unknown => Option.getOrUndefined(Schema.decodeOption(Json)(frame))

/** A subject with `n` questions asked, the last on a card. */
const asked = (n: number) => (d: LearningSubjectDetail | null) => d !== null && d.questions.length === n && d.questions.at(-1)?.request_id != null
const shim = ensureShim()

const RUN = "export const run = () => {\n  return 1\n}\n"

/** A value's field, when it's an object's. */
const field = (v: unknown, ...path: ReadonlyArray<string>): unknown =>
  path.reduce<unknown>((x, k) => (typeof x === "object" && x !== null ? Object.entries(x).find(([n]) => n === k)?.[1] : undefined), v)

describe.skipIf(shim === null)("a subject's guide on a whole server", () => {
  it.live("is written and published by its agent, read in editors with a language server, and answers what is asked on it", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const repo = yield* gitRepo
      yield* fs.makeDirectory(`${repo}/src`, { recursive: true })
      yield* fs.writeFileString(`${repo}/src/run.ts`, RUN)
      // The project's own language server, where the board looks first.
      yield* fs.makeDirectory(`${repo}/node_modules/.bin`, { recursive: true })
      yield* fs.symlink(FAKE_LSP, `${repo}/node_modules/.bin/typescript-language-server`)
      const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
      const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
      const claudeHome = `${dataDir}/claude-home`
      yield* fs.makeDirectory(claudeHome, { recursive: true })
      const claude = yield* http["configs.create"]({ config: { name: "Claude", agent: "claude", config_dir: claudeHome } })
      const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [claude.id] } })
      yield* http["host.updateSettings"]({ patch: { experiments: ["learning"] } })
      const project = yield* http["projects.create"]({ project: { profile_id: profile.id, name: "Roadbook", repo_path: repo } })

      yield* Effect.gen(function* () {
        const socket = yield* RpcClient.make(CliRpcs)
        /** What `read` gives once it `holds`, read again each time the subject's thread's run is over. Started before what it waits for. */
        const until = <A, E>(read: Effect.Effect<A, E>, holds: (a: A) => boolean) =>
          socket["board.watch"]({}).pipe(
            Stream.filter((m) => isTask(m) && m.task.task_type === "learning" && !m.task.running),
            Stream.mapEffect(() => read),
            Stream.filter(holds),
            Stream.take(1),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
            Effect.forkChild({ startImmediately: true }),
          )
        const subjects = http["learning.subjects"]({ project_id: project.id })
        const detailOf = (id: SubjectId) => http["learning.subject"]({ id })
        const first = Effect.flatMap(subjects, (all) => (all[0] === undefined ? Effect.succeed(null) : detailOf(all[0].id)))

        // Its thread starts: the guide written and published, the objectives registered, the first question asked.
        const started = yield* until(first, asked(1))
        const made = yield* http["learning.create"]({
          subject: { project_id: project.id, name: "The language", scope: "fake-quiz fake-guide repo:src/run.ts" },
        })
        assert.isNull(made.guide_at)
        const detail = (yield* Fiber.join(started)) ?? assert.fail("no subject")
        const id = detail.subject.id
        assert.isNotNull(detail.subject.guide_at)
        const guide = yield* http["learning.guide"]({ id })
        assert.deepStrictEqual(
          guide.pages.map((p) => [p.path, p.title]),
          [
            ["index", "The fake subject"],
            ["how-it-runs", "How it runs"],
          ],
        )
        assert.include(guide.pages[1]?.content ?? "", "```editor repo:src/run.ts")

        // An editor's file, and the user's copy of it: the repository's file is as it was.
        const file = { root: "repo", path: "src/run.ts" } as const
        const own = yield* http["learning.file"]({ id, file })
        assert.deepStrictEqual([own.content, own.edited, own.language], [RUN, false, "typescript"])
        const starter = yield* http["learning.file"]({ id, file: { root: "work", path: "exercises/first.ts" } })
        assert.include(starter.content, "make this return 42")
        assert.isTrue((yield* http["learning.saveFile"]({ id, file, content: RUN.replace("1", "2") })).edited)
        assert.strictEqual(yield* fs.readFileString(`${repo}/src/run.ts`), RUN)

        // Its language server, over the socket its ticket opens: started in the repository, the protocol's messages
        // one to a frame, either way.
        const ticket = yield* http["learning.languageServer"]({ id, language: "typescript" })
        assert.deepStrictEqual([ticket.id, ticket.repo_uri], ["typescript", `file://${repo}`])
        const none = yield* Effect.flip(http["learning.languageServer"]({ id, language: "cobol" }))
        assert.strictEqual(none._tag, "Unavailable")
        yield* Effect.gen(function* () {
          const sock = yield* Socket.makeWebSocket(`ws://127.0.0.1:${port}/api/lsp/${ticket.ticket}`)
          const reader = yield* sock.reader
          const writer = yield* sock.writer
          /** The next message that `fits`, those before it dropped. */
          const next = (fits: (m: unknown) => boolean) =>
            reader.pull.pipe(
              Effect.map((frames) => frames.map((f) => parse(typeof f === "string" ? f : new TextDecoder().decode(f))).find(fits)),
              Effect.repeat({ until: (m) => m !== undefined }),
            )
          yield* writer.write(text({ jsonrpc: "2.0", id: 1, method: "initialize", params: { processId: null, rootUri: null, capabilities: {} } }))
          const hello = yield* next((m) => field(m, "id") === 1)
          assert.strictEqual(field(hello, "result", "serverInfo", "name"), "fake-lsp")
          // The host said where it works, though its client named another root.
          assert.strictEqual(field(hello, "result", "serverInfo", "root"), ticket.repo_uri)
          // A ping is the board's own, not the protocol's: the server never sees it.
          yield* writer.write("ping")
          const uri = `${ticket.repo_uri}/src/run.ts`
          yield* writer.write(
            text({
              jsonrpc: "2.0",
              method: "textDocument/didOpen",
              params: { textDocument: { uri, languageId: "typescript", version: 1, text: "const a = fake-error\n" } },
            }),
          )
          const diagnosed = yield* next((m) => field(m, "method") === "textDocument/publishDiagnostics")
          assert.strictEqual(field(diagnosed, "params", "uri"), uri)
          assert.include(text(field(diagnosed, "params", "diagnostics")), "fake-lsp: an error here")
          yield* writer.write(
            text({ jsonrpc: "2.0", id: 2, method: "textDocument/hover", params: { textDocument: { uri }, position: { line: 0, character: 6 } } }),
          )
          const hover = yield* next((m) => field(m, "id") === 2)
          assert.strictEqual(field(hover, "result", "contents", "value"), "fake-lsp hover: `a`")
        }).pipe(Effect.scoped, Effect.provide(Socket.layerWebSocketConstructorGlobal))
        // A ticket opens one socket, once.
        const again = yield* HttpClient.get(`http://127.0.0.1:${port}/api/lsp/${ticket.ticket}`).pipe(Effect.provide(FetchHttpClient.layer))
        assert.strictEqual(again.status, 403)

        // A question on a passage, asked while a quiz question waits: the agent answers under the passage, and the
        // quiz question's card is open again after it.
        const card = detail.questions[0]?.request_id
        const answered = yield* until(
          Effect.all([http["learning.guide"]({ id }), detailOf(id)], { concurrency: 1 }),
          ([g, d]: readonly [LearningGuide, LearningSubjectDetail]) => g.comments.some((c) => !awaitsAnswer(c)) && d.questions[0]?.request_id !== card,
        )
        const comment = yield* http["learning.ask"]({
          id,
          question: { page: "index", quote: "its first state", anchor: { before: "A chart runs from " }, text: "Why the first?" },
        })
        assert.deepStrictEqual([comment.number, awaitsAnswer(comment)], [1, true])
        const [after, quiz] = yield* Fiber.join(answered)
        assert.deepStrictEqual(
          after.comments[0]?.messages.map((m) => [m.by, m.text]),
          [
            ["user", "Why the first?"],
            ["agent", "fake answer for C1: it is **so** because the code says so."],
          ],
        )
        const open = quiz.questions[0]
        assert.deepStrictEqual([quiz.questions.length, open?.mark, open?.answer], [1, null, null])
        // The card opened again takes the answer: marked, and the next question asked.
        const marked = yield* until(detailOf(id), (d) => d.questions.length === 2)
        yield* http["threads.answerQuestion"]({
          task_id: quiz.subject.task_id ?? assert.fail("no thread"),
          request_id: open?.request_id ?? assert.fail("no card"),
          text: "fake answer",
        })
        assert.strictEqual((yield* Fiber.join(marked)).questions[0]?.mark, "correct")
      }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)), Effect.timeout("120 seconds"))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
