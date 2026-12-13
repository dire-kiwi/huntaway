import { Effect } from "effect"
import { scopedHttpServer } from "./helpers.ts"

export interface FakeAnswer {
  readonly status: number
  readonly headers?: Readonly<Record<string, string>>
  readonly body?: string
}

export interface FakeSpacePort {
  readonly port: number
  readonly answers: Map<string, FakeAnswer>
  readonly asked: Array<string>
}

export const fakeSpacePort = Effect.gen(function* () {
  const answers = new Map<string, FakeAnswer>()
  const asked: Array<string> = []
  const port = yield* scopedHttpServer((req, res) => {
    const path = req.url ?? "/"
    asked.push(path)
    const a = answers.get(path)
    if (a === undefined) res.writeHead(404).end("not found")
    else res.writeHead(a.status, { ...a.headers }).end(a.body ?? "")
  })
  return { port, answers, asked } satisfies FakeSpacePort
})
