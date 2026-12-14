import { assert, describe } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import { itLiveHttp, McpAnswer, mcpSecret, queryDb, seedMcpRun, sseEvents, startServer } from "./helpers.ts"

const RUN = "e2e-run-1"
const headers = (secret: string, more: Readonly<Record<string, string>> = {}) => ({ authorization: `Bearer ${secret}`, ...more })

describe("MCP over HTTP, on a whole server", () => {
  itLiveHttp(
    "a run's tools/call is answered as an event stream, once, and again on reconnecting",
    Effect.gen(function* () {
      const { port, token, dataDir } = yield* startServer(["--no-agents"])
      yield* seedMcpRun(dataDir, RUN)

      const client = yield* HttpClient.HttpClient
      const url = `http://127.0.0.1:${port}/api/mcp/${RUN}/huntaway`
      const call = { jsonrpc: "2.0", id: 7, method: "tools/call", params: { name: "no_such_tool", arguments: {} } }

      for (const secret of [token, mcpSecret(token, "another-run")]) {
        const refused = yield* client.execute(
          HttpClientRequest.post(url).pipe(HttpClientRequest.setHeaders(headers(secret)), HttpClientRequest.bodyJsonUnsafe(call)),
        )
        assert.strictEqual(refused.status, 401)
      }

      const secret = mcpSecret(token, RUN)
      const response = yield* client.execute(
        HttpClientRequest.post(url).pipe(
          HttpClientRequest.setHeaders(headers(secret, { accept: "application/json, text/event-stream" })),
          HttpClientRequest.bodyJsonUnsafe(call),
        ),
      )
      assert.deepStrictEqual([response.status, response.headers["content-type"]], [200, "text/event-stream"])
      const [prime, last] = sseEvents(yield* response.text)
      assert.isTrue(prime?.id !== undefined && prime.data === "", "a priming event first")
      const answer = yield* Schema.decodeEffect(McpAnswer)(last?.data ?? "")
      assert.deepStrictEqual([answer.id, answer.result.content?.[0]?.text, answer.result.isError], [7, "Error: unknown tool no_such_tool", true])

      const rows = yield* queryDb(
        dataDir,
        (sql) => sql<{ readonly run_id: string; readonly status: string; readonly error: string | null }>`SELECT run_id, status, error FROM mcp_calls`,
        true,
      )
      assert.deepStrictEqual(rows, [{ run_id: RUN, status: "done", error: "unknown tool no_such_tool" }])

      const again = yield* client.execute(
        HttpClientRequest.get(url).pipe(HttpClientRequest.setHeaders(headers(secret, { accept: "text/event-stream", "last-event-id": prime?.id ?? "" }))),
      )
      const [primeAgain, lastAgain] = sseEvents(yield* again.text)
      assert.strictEqual(primeAgain?.id, prime?.id)
      assert.deepStrictEqual(yield* Schema.decodeEffect(McpAnswer)(lastAgain?.data ?? ""), answer)
    }),
  )
})
