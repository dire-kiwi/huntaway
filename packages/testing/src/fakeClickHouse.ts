import { Effect, Option, Schema } from "effect"
import type { IncomingHttpHeaders } from "node:http"
import { gunzipSync } from "node:zlib"
import { scopedHttpServer } from "./helpers.ts"

export interface FakeInsert {
  readonly query: string
  readonly params: URLSearchParams
  readonly headers: IncomingHttpHeaders
  readonly rows: ReadonlyArray<Record<string, unknown>>
}

export interface FakeClickHouse {
  url: string
  readonly inserts: Array<FakeInsert>
  fail: { readonly status: number; readonly code: number; times?: number } | null
}

const JsonRow = Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown))

export const fakeClickHouse = Effect.gen(function* () {
  const fake: FakeClickHouse = { url: "", inserts: [], fail: null }
  const port = yield* scopedHttpServer((req, res, raw) => {
    const params = new URL(req.url ?? "/", "http://x").searchParams
    const failing = fake.fail
    if (failing !== null) {
      if (failing.times !== undefined && --failing.times <= 0) fake.fail = null
      res
        .writeHead(failing.status, { "X-ClickHouse-Exception-Code": String(failing.code) })
        .end(`Code: ${failing.code}. DB::Exception: failed on purpose. (version 26.8.36.3 (official build))`)
      return
    }
    const body = req.headers["content-encoding"] === "gzip" ? gunzipSync(raw) : raw
    const inQuery = params.get("query")
    const rows =
      inQuery === null
        ? []
        : body
            .toString("utf8")
            .split("\n")
            .filter(Boolean)
            .flatMap((l) => Option.toArray(Schema.decodeOption(JsonRow)(l)))
    fake.inserts.push({ query: inQuery ?? body.toString("utf8"), params, headers: req.headers, rows })
    res.writeHead(200).end("")
  })
  fake.url = `http://127.0.0.1:${port}`
  return fake
})
