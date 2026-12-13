import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { brotliCompressSync, gzipSync } from "node:zlib"
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { HttpClient, HttpClientRequest, HttpRouter, HttpServerResponse } from "effect/http"
import { TestPlatform } from "@huntaway/testing"
import { acceptsEncoding, isCompressibleType, ResponseCompression, StaticUi } from "./routes.ts"

const script = `console.log("${"the board ".repeat(400)}")\n`
const ui = mkdtempSync(`${tmpdir()}/huntaway-ui-`)
mkdirSync(`${ui}/assets`)
writeFileSync(`${ui}/index.html`, "<!doctype html><title>Huntaway</title>")
writeFileSync(`${ui}/assets/index-abc.js`, script)
writeFileSync(`${ui}/assets/index-abc.js.br`, brotliCompressSync(script))
writeFileSync(`${ui}/assets/index-abc.js.gz`, gzipSync(script))
writeFileSync(`${ui}/assets/small-abc.js`, "export {}\n")

const served = HttpRouter.serve(StaticUi, { disableListenLog: true, disableLogger: true }).pipe(
  Layer.provideMerge(NodeHttpServer.layerTest),
  Layer.provideMerge(TestPlatform({ uiDir: ui })),
)
const get = (path: string, enc: string, extra: Record<string, string> = {}) =>
  Effect.flatMap(HttpClient.HttpClient, (c) => c.execute(HttpClientRequest.get(path, { headers: { "accept-encoding": enc, ...extra } }))).pipe(
    Effect.flatMap((r) => Effect.map(r.text, (text) => ({ status: r.status, h: r.headers, text }))),
  )

describe("StaticUi & ResponseCompression", () => {
  it.effect("serves precompressed brotli/gzip/raw with distinct ETags, 304, fallbacks, and Accept-Encoding parsing", () =>
    Effect.gen(function* () {
      const br = yield* get("/assets/index-abc.js", "gzip, deflate, br")
      assert.deepStrictEqual([br.status, br.h["content-encoding"], br.h["content-type"], br.text], [200, "br", "text/javascript; charset=utf-8", script])
      assert.deepStrictEqual([br.h["vary"], br.h["cache-control"]], ["Accept-Encoding", "public, max-age=31536000, immutable"])
      const gz = yield* get("/assets/index-abc.js", "br;q=0, gzip")
      assert.deepStrictEqual([gz.h["content-encoding"], gz.h["content-type"], gz.text], ["gzip", "text/javascript; charset=utf-8", script])
      const raw = yield* get("/assets/index-abc.js", "identity")
      assert.deepStrictEqual(
        [raw.h["content-encoding"], raw.h["vary"], raw.h["content-length"], raw.text],
        [undefined, "Accept-Encoding", String(script.length), script],
      )
      assert.strictEqual(new Set([br.h["etag"], gz.h["etag"], raw.h["etag"]]).size, 3)

      const tag = br.h["etag"] ?? ""
      const again = yield* get("/assets/index-abc.js", "br", { "if-none-match": tag })
      const other = yield* get("/assets/index-abc.js", "identity", { "if-none-match": tag })
      assert.deepStrictEqual([again.status, again.h["vary"], other.status, other.h["content-encoding"]], [304, "Accept-Encoding", 200, undefined])

      const small = yield* get("/assets/small-abc.js", "br, gzip")
      assert.deepStrictEqual([small.status, small.h["content-encoding"], small.text], [200, undefined, "export {}\n"])
      const page = yield* get("/board/p1", "br, gzip", { accept: "text/html" })
      assert.deepStrictEqual([page.status, page.h["cache-control"], (yield* get("/assets/missing.js", "br")).status], [200, "no-cache", 404])
      assert.include(page.text, "<title>Huntaway</title>")
      assert.deepStrictEqual(
        ["gzip, deflate, br", "BR;Q=0.5", "br;q=0, gzip", "identity", undefined].map((h) => acceptsEncoding(h, "br")),
        [true, true, false, false, false],
      )
      assert.deepStrictEqual(
        ["*", "*;q=0", "gzip;q=0, *"].map((h) => acceptsEncoding(h, "gzip")),
        [true, false, false],
      )
    }).pipe(Effect.provide(served)),
  )

  const bigNdjson = `{"ok":true,"text":"${"huntaway wire reduction ".repeat(120)}"}\n`
  const compressedApi = HttpRouter.serve(
    Layer.mergeAll(
      HttpRouter.use((r) =>
        Effect.all(
          [
            r.add("GET", "/api/ndjson", HttpServerResponse.text(bigNdjson, { contentType: "application/x-ndjson" })),
            r.add("GET", "/api/small", HttpServerResponse.text('{"ok":true}\n', { contentType: "application/x-ndjson" })),
            r.add("GET", "/api/sse", HttpServerResponse.text(`data: ${"x".repeat(2048)}\n\n`, { contentType: "text/event-stream" })),
          ],
          { concurrency: 1, discard: true },
        ),
      ),
      ResponseCompression,
    ),
    { disableListenLog: true, disableLogger: true },
  ).pipe(Layer.provideMerge(NodeHttpServer.layerTest))

  it.effect("compresses large NDJSON responses, skips small/SSE, and classifies content types", () =>
    Effect.gen(function* () {
      const [br, gz, small, sse] = [
        yield* get("/api/ndjson", "br, gzip"),
        yield* get("/api/ndjson", "gzip"),
        yield* get("/api/small", "br, gzip"),
        yield* get("/api/sse", "br, gzip"),
      ]
      assert.deepStrictEqual([br.status, br.h["content-encoding"], br.text], [200, "br", bigNdjson])
      assert.deepStrictEqual([gz.status, gz.h["content-encoding"], gz.text], [200, "gzip", bigNdjson])
      assert.deepStrictEqual([small.h["content-encoding"], small.text, sse.h["content-encoding"]], [undefined, '{"ok":true}\n', undefined])
      const cts = ["application/x-ndjson", "application/json; charset=utf-8", "text/plain", "text/event-stream", "image/png"]
      assert.deepStrictEqual(cts.map(isCompressibleType), [true, true, true, false, false])
    }).pipe(Effect.provide(compressedApi)),
  )
})
