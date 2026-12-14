import { assert, describe } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import { PluginId } from "@huntaway/contracts"
import { httpClient, itLiveHttp, mcpCaller, seedMcpRun, startServer } from "./helpers.ts"

const RUN = "e2e-docs-run"
const Published = Schema.fromJsonString(Schema.Struct({ slug: Schema.String, version: Schema.Finite, url: Schema.String }))
const UploadUrl = Schema.fromJsonString(Schema.Struct({ upload_url: Schema.String }))
const Uploaded = Schema.fromJsonString(Schema.Struct({ id: Schema.String }))
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC", "base64")

describe("the docs plugin, on a whole server", () => {
  itLiveHttp(
    "a run publishes a document through the docs server, and the plugin's page at its link shows it",
    Effect.gen(function* () {
      const s = yield* startServer(["--no-agents"])
      yield* seedMcpRun(s.dataDir, RUN, { inProcess: true })
      const mcp = yield* mcpCaller(s, RUN, "docs")

      const answer = yield* mcp.call("publish_document", { title: "Rollout plan", pages: [{ path: "index", content: "# Rollout plan\n\nShip it.\n" }] })
      assert.isFalse(answer.error, answer.text)
      const published = yield* Schema.decodeEffect(Published)(answer.text)
      assert.deepStrictEqual([published.slug, published.version], ["rollout-plan", 1])
      const url = new URL(published.url)
      assert.deepStrictEqual([url.pathname, url.port], ["/docs/e2e/d/rollout-plan/", String(s.port)])

      const rpc = yield* httpClient(s.port, s.token)
      const page = yield* rpc["plugins.page"]({
        plugin: PluginId.make("docs"),
        slot: "page",
        path: url.pathname.slice("/docs/".length),
        query: {},
        task_id: null,
      })
      assert.strictEqual(page.type, "html")
      assert.include(page.type === "html" ? page.html : "", "Ship it.")

      const { upload_url } = yield* Schema.decodeEffect(UploadUrl)((yield* mcp.call("create_upload_url", {})).text)
      assert.strictEqual(new URL(upload_url).port, String(s.port))
      const client = yield* HttpClient.HttpClient
      const sent = yield* client.execute(HttpClientRequest.post(upload_url).pipe(HttpClientRequest.bodyUint8Array(PNG, "image/png")))
      const sentText = yield* sent.text
      assert.strictEqual(sent.status, 200, sentText)
      const uploaded = yield* Schema.decodeEffect(Uploaded)(sentText)
      const withImage = yield* mcp.call("publish_document", {
        title: "Chart",
        pages: [{ path: "index", content: "# Chart\n\n![A dot](images/dot.png)\n" }],
        images: [{ name: "images/dot.png", upload: uploaded.id }],
      })
      assert.isFalse(withImage.error, withImage.text)
      const chart = yield* rpc["plugins.page"]({ plugin: PluginId.make("docs"), slot: "page", path: "e2e/d/chart/", query: {}, task_id: null })
      assert.include(chart.type === "html" ? chart.html : "", "data:image/avif")
    }),
  )
})
