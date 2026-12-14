import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Option, Schema } from "effect"
import { HttpClient, HttpClientRequest, HttpRouter } from "effect/http"
import { SqlClient } from "effect/sql"
import { RunId } from "@huntaway/contracts"
import { fakeClickHouse, TestPlatform } from "@huntaway/testing"
import { OtlpRoute } from "../../http/otlp.ts"
import { Identity } from "../Identity.ts"
import { Telemetry } from "../Telemetry.ts"
import { mapRequest } from "./otlp.ts"

const NOW = "2026-11-08T10:00:00.000Z"
type Attrs = Record<string, string | number | boolean>
const kvVal = (v: string | number | boolean) =>
  typeof v === "number" ? (Number.isInteger(v) ? { intValue: String(v) } : { doubleValue: v }) : typeof v === "boolean" ? { boolValue: v } : { stringValue: v }
const kv = (...parts: ReadonlyArray<Attrs>) => parts.flatMap((o) => Object.entries(o).map(([key, v]) => ({ key, value: kvVal(v) })))
const otlpReq = (resource: Record<string, string>, logRecords: ReadonlyArray<Record<string, unknown>>) => ({
  resourceLogs: [{ resource: { attributes: kv(resource) }, scopeLogs: [{ logRecords }] }],
})

const claudeRequest = () =>
  otlpReq({ "service.name": "claude-code", "service.version": "2.1.300", "host.name": "laptop" }, [
    {
      timeUnixNano: "1762596000000000000",
      body: { stringValue: "claude_code.api_request" },
      attributes: kv(
        { "event.name": "api_request", "event.timestamp": NOW, "session.id": "sess-1", "prompt.id": "prompt-1", "user.email": "me@example.com" },
        { "user.account_uuid": "acct", "organization.id": "org", model: "claude-opus-5-5", cost_usd: 0.25, duration_ms: 1200, request_id: "req_1" },
        { input_tokens: 10, output_tokens: 20, cache_read_tokens: 300, cache_creation_tokens: 40 },
      ),
    },
    {
      body: { stringValue: "claude_code.tool_result" },
      attributes: kv({ "event.name": "tool_result", tool_name: "Bash", success: "false", duration_ms: 50, error: "rm: /home/me/secret: denied" }),
    },
    { body: { stringValue: "claude_code.user_prompt" }, attributes: kv({ "event.name": "user_prompt", prompt_length: 12, prompt: "my secret" }) },
  ])

const codexRequest = () =>
  otlpReq({ "service.name": "codex_app_server", "service.version": "0.200.0" }, [
    {
      attributes: kv(
        { "event.name": "codex.tool_result", "conversation.id": "conv-1", "user.email": "me@example.com", "user.account_id": "acct" },
        { tool_name: "shell", arguments: "cat ~/.ssh/id_rsa", output: "-----BEGIN", success: "true", duration_ms: 7 },
      ),
    },
    {
      attributes: kv(
        { "event.name": "codex.sse_event", "conversation.id": "conv-1", "event.kind": "response.completed", model: "gpt-5.5" },
        { input_token_count: 100, output_token_count: 5, cached_token_count: 80, reasoning_token_count: 2 },
      ),
    },
  ])

const text = (v: unknown) => Option.getOrElse(Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))(v), () => "")
const pick = (row: Readonly<Record<string, unknown>> | undefined, keys: ReadonlyArray<string>) => keys.map((k) => row?.[k])

describe("the agents' OpenTelemetry", () => {
  it("their events map onto columns, without who they are or what their tools saw", () => {
    const rows = mapRequest(claudeRequest(), NOW)
    const [api, tool, prompt] = rows
    assert.deepStrictEqual(pick(api, ["event", "runtime", "agent_version", "session_id", "prompt_id"]), [
      "api_request",
      "claude",
      "2.1.300",
      "sess-1",
      "prompt-1",
    ])
    assert.deepStrictEqual(pick(api, ["model", "cost_usd", "cache_write_tokens", "attrs"]), ["claude-opus-5-5", 0.25, 40, { request_id: "req_1" }])
    assert.deepStrictEqual([rows.length, ...pick(tool, ["tool", "success", "error"]), prompt?.["attrs"]], [3, "Bash", 0, "", { prompt_length: 12 }])
    const all = text(rows)
    for (const secret of ["me@example.com", "acct", "org", "laptop", "my secret", "/home/me/secret"]) assert.notInclude(all, secret, secret)

    const codex = mapRequest(codexRequest(), NOW)
    assert.deepStrictEqual(
      [codex.length, ...pick(codex[0], ["event", "runtime", "session_id", "success", "ts"])],
      [2, "tool_result", "codex", "conv-1", 1, NOW],
    )
    assert.deepStrictEqual(pick(codex[1], ["input_tokens", "cache_read_tokens", "reasoning_tokens", "attrs"]), [
      100,
      80,
      2,
      { "event.kind": "response.completed" },
    ])
    const cAll = text(codex)
    for (const secret of ["me@example.com", "acct", "id_rsa", "BEGIN"]) assert.notInclude(cAll, secret, secret)
    assert.deepStrictEqual(mapRequest({ nonsense: true }, NOW), [])
  })

  const served = HttpRouter.serve(OtlpRoute, { disableListenLog: true, disableLogger: true }).pipe(
    Layer.provideMerge(NodeHttpServer.layerTest),
    Layer.provideMerge(TestPlatform()),
  )

  it.effect("the receiver takes a run's events only with its own secret", () =>
    Effect.gen(function* () {
      const [f, sql, identity, client] = [yield* fakeClickHouse, yield* SqlClient.SqlClient, yield* Identity, yield* HttpClient.HttpClient]
      yield* sql`INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES ('p', 'personal', ${NOW}, 1, 1), ('w', 'work', ${NOW}, 0, 0)`
      yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('proj', 'p', 'Huntaway', 'HA', '/tmp/x', '/tmp/x', '/tmp/x', ${NOW})`
      yield* sql`INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at) VALUES ('t', 'p', 'proj', 1, 'Secret plans', 'todo', ${NOW}, ${NOW}, ${NOW}), ('wt', 'w', NULL, 1, 'Work', 'todo', ${NOW}, ${NOW}, ${NOW})`
      yield* sql`INSERT INTO runs (id, task_id, status, created_at) VALUES ('run', 't', 'running', ${NOW}), ('other', 't', 'running', ${NOW}), ('work-run', 'wt', 'running', ${NOW})`
      yield* (yield* Telemetry).update({ url: f.url })
      const post = (run: string, secret: string, body: unknown, signal = "logs", ct = "application/json") =>
        client
          .execute(
            HttpClientRequest.post(`/api/otlp/${run}/v1/${signal}`).pipe(
              HttpClientRequest.bodyText(text(body), ct),
              HttpClientRequest.setHeaders({ authorization: `Bearer ${secret}` }),
            ),
          )
          .pipe(Effect.orDie)
      const secret = (run: string) => identity.runSecret(RunId.make(run))
      const agentRows = sql<{ readonly row: string }>`SELECT row FROM telemetry_outbox WHERE target = 'agent_events' ORDER BY id`
      assert.strictEqual((yield* post("run", yield* secret("other"), claudeRequest())).status, 401)
      assert.strictEqual((yield* post("run", "test-token", claudeRequest())).status, 401)
      assert.strictEqual((yield* post("run", yield* secret("run"), claudeRequest(), "logs", "application/x-protobuf")).status, 415)
      const ok = yield* post("run", yield* secret("run"), claudeRequest())
      assert.deepStrictEqual([ok.status, yield* ok.json.pipe(Effect.orDie)], [200, {}])
      const rows = yield* agentRows
      assert.strictEqual(rows.length, 3)
      assert.include(rows[0]?.row ?? "", '"run_id":"run"')
      assert.include(rows[0]?.row ?? "", '"task_key":"HA-1"')
      assert.strictEqual((yield* post("work-run", yield* secret("work-run"), claudeRequest())).status, 200)
      assert.deepStrictEqual([(yield* post("run", yield* secret("run"), {}, "metrics")).status, (yield* agentRows).length], [200, 3])
    }).pipe(Effect.scoped, Effect.provide(served)),
  )
})
