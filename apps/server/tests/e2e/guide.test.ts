import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option, Schema } from "effect"
import { FetchHttpClient, HttpClient } from "effect/http"
import { Socket } from "effect/socket"
import { awaitsAnswer } from "@huntaway/contracts"
import type { LearningGuide, LearningSubjectDetail, SubjectId } from "@huntaway/contracts"
import { ensureShim, FAKE_LSP, gitRepo } from "@huntaway/testing"
import { itLive, setupLearning, untilLearning, withSocket } from "./helpers.ts"

const Json = Schema.fromJsonString(Schema.Unknown)
const text = (v: unknown): string => Option.getOrThrow(Schema.encodeOption(Json)(v))
const parse = (frame: string): unknown => Option.getOrUndefined(Schema.decodeOption(Json)(frame))
const asked = (n: number) => (d: LearningSubjectDetail | null) => d !== null && d.questions.length === n && d.questions.at(-1)?.request_id != null
const shim = ensureShim()
const RUN = "export const run = () => {\n  return 1\n}\n"

const field = (v: unknown, ...path: ReadonlyArray<string>): unknown =>
  path.reduce<unknown>((x, k) => (typeof x === "object" && x !== null ? Object.entries(x).find(([n]) => n === k)?.[1] : undefined), v)

describe.skipIf(shim === null)("a subject's guide on a whole server", () => {
  itLive(
    "is written and published by its agent, read in editors with a language server, and answers what is asked on it",
    Effect.gen(function* () {
      const [fs, repo] = [yield* FileSystem.FileSystem, yield* gitRepo]
      yield* fs.makeDirectory(`${repo}/src`, { recursive: true })
      yield* fs.writeFileString(`${repo}/src/run.ts`, RUN)
      yield* fs.makeDirectory(`${repo}/node_modules/.bin`, { recursive: true })
      yield* fs.symlink(FAKE_LSP, `${repo}/node_modules/.bin/typescript-language-server`)
      const { port, token, http, profile } = yield* setupLearning
      const project = yield* http["projects.create"]({ project: { profile_id: profile.id, name: "Roadbook", repo_path: repo } })

      yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const detailOf = (id: SubjectId) => http["learning.subject"]({ id })
          const first = Effect.flatMap(http["learning.subjects"]({ project_id: project.id }), (all) =>
            all[0] === undefined ? Effect.succeed(null) : detailOf(all[0].id),
          )
          const started = yield* untilLearning(socket, () => true, first, asked(1))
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

          const file = { root: "repo", path: "src/run.ts" } as const
          const own = yield* http["learning.file"]({ id, file })
          assert.deepStrictEqual([own.content, own.edited, own.language], [RUN, false, "typescript"])
          assert.include((yield* http["learning.file"]({ id, file: { root: "work", path: "exercises/first.ts" } })).content, "make this return 42")
          assert.isTrue((yield* http["learning.saveFile"]({ id, file, content: RUN.replace("1", "2") })).edited)
          assert.strictEqual(yield* fs.readFileString(`${repo}/src/run.ts`), RUN)

          const ticket = yield* http["learning.languageServer"]({ id, language: "typescript" })
          assert.deepStrictEqual([ticket.id, ticket.repo_uri], ["typescript", `file://${repo}`])
          assert.strictEqual((yield* Effect.flip(http["learning.languageServer"]({ id, language: "cobol" })))._tag, "Unavailable")
          yield* Effect.gen(function* () {
            const sock = yield* Socket.makeWebSocket(`ws://127.0.0.1:${port}/api/lsp/${ticket.ticket}`)
            const [reader, writer] = [yield* sock.reader, yield* sock.writer]
            const next = (fits: (m: unknown) => boolean) =>
              reader.pull.pipe(
                Effect.map((frames) => frames.map((f) => parse(typeof f === "string" ? f : new TextDecoder().decode(f))).find(fits)),
                Effect.repeat({ until: (m) => m !== undefined }),
              )
            yield* writer.write(text({ jsonrpc: "2.0", id: 1, method: "initialize", params: { processId: null, rootUri: null, capabilities: {} } }))
            const hello = yield* next((m) => field(m, "id") === 1)
            assert.deepStrictEqual([field(hello, "result", "serverInfo", "name"), field(hello, "result", "serverInfo", "root")], ["fake-lsp", ticket.repo_uri])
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
            assert.strictEqual(field(yield* next((m) => field(m, "id") === 2), "result", "contents", "value"), "fake-lsp hover: `a`")
          }).pipe(Effect.scoped, Effect.provide(Socket.layerWebSocketConstructorGlobal))
          assert.strictEqual(
            (yield* HttpClient.get(`http://127.0.0.1:${port}/api/lsp/${ticket.ticket}`).pipe(Effect.provide(FetchHttpClient.layer))).status,
            403,
          )

          const card = detail.questions[0]?.request_id
          const answered = yield* untilLearning(
            socket,
            () => true,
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
          const marked = yield* untilLearning(
            socket,
            () => true,
            detailOf(id),
            (d) => d.questions.length === 2,
          )
          yield* http["threads.answerQuestion"]({
            task_id: quiz.subject.task_id ?? assert.fail("no thread"),
            request_id: open?.request_id ?? assert.fail("no card"),
            text: "fake answer",
          })
          assert.strictEqual((yield* Fiber.join(marked)).questions[0]?.mark, "correct")
        }),
      ).pipe(Effect.timeout("120 seconds"))
    }),
  )
})
