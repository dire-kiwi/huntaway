import { assert, describe, it } from "@effect/vitest"
import { Context, DateTime, Effect, FileSystem, Layer, Option, Result, Schema, type Scope } from "effect"
import { TestClock } from "effect/testing"
import { SqlClient } from "effect/sql"
import { ProfileId, RunId, TaskId } from "@huntaway/contracts"
import { fakeClickHouse, tempDir, TestPlatform, type FakeClickHouse } from "@huntaway/testing"
import { Identity } from "./Identity.ts"
import { LIMITS, stringMap, Telemetry } from "./Telemetry.ts"
import { badRows, ClickHouseError, setupError, splitUrl, statements } from "./telemetry/clickhouse.ts"
import { SCHEMA, TABLES } from "./telemetry/schema.ts"
import { TelemetryRepo } from "./TelemetryRepo.ts"

const AT = "2026-11-08T10:00:00.000Z"
const JsonRow = Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown))
const Platform = TestPlatform()
type Env = Layer.Success<typeof Platform> | Scope.Scope

const board = (url: string | null) =>
  Effect.gen(function* () {
    const [sql, t] = [yield* SqlClient.SqlClient, yield* Telemetry]
    const [p, work] = [ProfileId.make("personal"), ProfileId.make("work")]
    const [task, workTask] = [TaskId.make("11111111-1111-1111-1111-111111111111"), TaskId.make("22222222-2222-2222-2222-222222222222")]
    yield* sql`INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES (${p}, 'personal', ${AT}, 1, 1), (${work}, 'work', ${AT}, 0, 0)`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('proj', ${p}, 'Huntaway', 'HA', '/tmp/x', '/tmp/x', '/tmp/x', ${AT})`
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at) VALUES (${task}, ${p}, 'proj', 1, 'Secret plans', 'todo', ${AT}, ${AT}, ${AT}), (${workTask}, ${work}, NULL, 1, 'Work thing', 'todo', ${AT}, ${AT}, ${AT})`
    if (url !== null) yield* t.update({ url, user: "huntaway_h", password: "pw" })
    return { sql, t, p, task, workTask, hostId: (yield* Identity).hostId }
  }).pipe(Effect.orDie)

type BoardCtx = Effect.Success<ReturnType<typeof board>> & { readonly f: FakeClickHouse }
const test = (name: string, f: (ctx: BoardCtx) => Generator<Effect.Effect<unknown, object | string | void, Env>, void, never>) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const fake = yield* fakeClickHouse
      const ctx = { ...(yield* board(fake.url)), f: fake }
      return yield* Effect.gen(() => f(ctx))
    }).pipe(Effect.scoped, Effect.provide(Platform)),
  )

type OutboxRow = { readonly id: number; readonly target: string; readonly row: string }
const outbox = Effect.flatMap(SqlClient.SqlClient, (sql) => sql<OutboxRow>`SELECT id, target, row FROM telemetry_outbox ORDER BY id`).pipe(
  Effect.map((rows) =>
    rows.map((r) => ({
      id: r.id,
      target: r.target,
      row: Option.getOrElse(Schema.decodeOption(JsonRow)(r.row), (): Readonly<Record<string, unknown>> => ({})),
    })),
  ),
  Effect.orDie,
)
const rowsOf = (target: string) => Effect.map(outbox, (rows) => rows.filter((r) => r.target === target).map((r) => r.row))
const another = (limits = LIMITS) => Layer.build(Layer.fresh(Telemetry.layerWith(limits))).pipe(Effect.map((ctx) => Context.get(ctx, Telemetry)))
const tokenOf = (f: FakeClickHouse, i: number) => f.inserts[i]?.params.get("insert_deduplication_token") ?? ""

describe("Telemetry", () => {
  it.effect("nothing is kept or sent without a ClickHouse", () =>
    Effect.gen(function* () {
      const { t, task } = yield* board(null)
      yield* t.emit("events", { event: "server_start" })
      yield* t.taskEvent(task, { event: "run_start" })
      yield* t.log("warn", "huntaway", "something")
      assert.deepStrictEqual([(yield* outbox).length, (yield* t.status).state], [0, "off"])
    }).pipe(Effect.scoped, Effect.provide(Platform)),
  )

  test("profile opt-in and title redaction", function* ({ t, task, workTask, sql, p, hostId }) {
    yield* t.taskEvent(task, { event: "task_status", status: "in_progress" })
    yield* t.taskEvent(workTask, { event: "task_status", status: "in_progress" })
    const rows = (yield* outbox).map((r) => r.row)
    const r0 = rows[0] ?? {}
    assert.deepStrictEqual(
      [rows.length, r0["profile"], r0["task_key"], r0["project_key"], r0["task_title"], r0["host_id"]],
      [1, "personal", "HA-1", "HA", "Secret plans", hostId],
    )
    assert.match(String(r0["ts"]), /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}$/)
    yield* sql`UPDATE profiles SET telemetry_titles = 0 WHERE id = ${p}`
    yield* t.taskEvent(task, { event: "task_status", status: "done" })
    assert.strictEqual((yield* outbox)[1]?.row["task_title"], "")
    yield* sql`UPDATE profiles SET telemetry = 0 WHERE id = ${p}`
    yield* t.taskEvent(task, { event: "task_status", status: "todo" })
    assert.strictEqual((yield* outbox).length, 2)
  })

  test("batch insert headers, dedup tokens, unique ids, and gzip", function* ({ f, t, hostId }) {
    for (let i = 0; i < 5; i++) yield* t.emit("events", { event: "error", error: `e${i}`, attrs: { n: i, empty: "" } })
    yield* t.emit("metrics", { name: "rss_bytes", value: 1, labels: {} })
    yield* t.flush
    const [ev, m] = f.inserts
    assert.deepStrictEqual(
      [f.inserts.length, ev?.query, ev?.params.get("database"), ev?.rows.length],
      [2, "INSERT INTO events FORMAT JSONEachRow", "huntaway", 5],
    )
    assert.deepStrictEqual(
      [m?.query, ev?.headers["x-clickhouse-user"], ev?.headers["x-clickhouse-key"], ev?.params.get("input_format_skip_unknown_fields")],
      ["INSERT INTO metrics FORMAT JSONEachRow", "huntaway_h", "pw", "1"],
    )
    assert.isTrue(tokenOf(f, 0).startsWith(`${hostId}:events:1-5:`))
    assert.deepStrictEqual(ev?.rows[2]?.["attrs"], { n: "2" })
    const st = yield* t.status
    assert.deepStrictEqual([(yield* outbox).length, st.state, st.sent], [0, "ok", 6])
    yield* t.emit("events", { event: "error", error: "b" })
    yield* t.flush
    assert.strictEqual(tokenOf(f, 2).split(":").slice(0, 3).join(":"), `${hostId}:events:7-7`)
    for (let i = 0; i < 50; i++) yield* t.emit("logs", { level: "warn", module: "x", message: "y".repeat(100) })
    yield* t.flush
    assert.deepStrictEqual([f.inserts[3]?.headers["content-encoding"], f.inserts[3]?.rows.length], ["gzip", 50])
  })

  test("failed batch retries with same token across restart; outbox enforces row limit", function* ({ f, t, hostId }) {
    for (let i = 0; i < 3; i++) yield* t.emit("events", { event: "error", error: `first ${i}` })
    f.fail = { status: 503, code: 0 }
    yield* t.flush
    const st = yield* t.status
    assert.deepStrictEqual([st.state, st.next_attempt_at !== null, (yield* outbox).length], ["retrying", true, 3])
    yield* t.emit("events", { event: "error", error: "later" })
    f.fail = null
    yield* (yield* another()).flush
    assert.strictEqual(f.inserts.length, 2)
    assert.deepStrictEqual(
      f.inserts[0]?.rows.map((r) => r["error"]),
      ["first 0", "first 1", "first 2"],
    )
    assert.deepStrictEqual(
      f.inserts[1]?.rows.map((r) => r["error"]),
      ["later"],
    )
    assert.isTrue(tokenOf(f, 0).startsWith(`${hostId}:events:1-3:`) && tokenOf(f, 1).startsWith(`${hostId}:events:4-4:`))
    const small = yield* another({ rows: 10, bytes: 1 << 20 })
    f.fail = { status: 503, code: 0 }
    for (let i = 0; i < 25; i++) yield* small.emit("events", { event: "error", error: `${i}` })
    yield* small.flush
    const left = (yield* outbox).map((r) => r.row["error"])
    assert.deepStrictEqual([left.length, left[0], Number(yield* (yield* TelemetryRepo).setting("telemetry_dropped"))], [9, "16", 16])
  })

  test("setup error backs off 30m; unreadable rows are dropped and counted", function* ({ f, t }) {
    yield* t.emit("events", { event: "error", error: "x" })
    f.fail = { status: 403, code: 516 }
    yield* t.flush
    let st = yield* t.status
    assert.deepStrictEqual([st.state, st.queued["events"]], ["error", 1])
    assert.match(st.last_error ?? "", /Code 516: failed on purpose/)
    const next = Option.map(DateTime.make(st.next_attempt_at ?? ""), DateTime.toEpochMillis)
    assert.isAbove(Option.getOrElse(next, () => 0) - DateTime.toEpochMillis(yield* DateTime.now), 25 * 60_000)
    yield* t.drainLogs
    assert.strictEqual((yield* outbox).length, 1)
    f.fail = { status: 400, code: 27, times: 1 }
    yield* t.update({ user: "huntaway_h" })
    yield* t.flush
    const rows = yield* outbox
    assert.deepStrictEqual([rows.length, rows[0]?.row["event"], rows[0]?.row["attrs"]], [1, "telemetry_dropped", { rows: "1" }])
    yield* t.flush
    st = yield* t.status
    assert.deepStrictEqual([f.inserts.at(-1)?.rows[0]?.["event"], st.dropped], ["telemetry_dropped", 0])
  })

  test("password, samples, test(), turning off, and invalid URLs/db", function* ({ f, t }) {
    yield* t.update({ password: " spaced " })
    const st = yield* t.status
    assert.deepStrictEqual([yield* (yield* TelemetryRepo).setting("telemetry_password"), st.has_password], [" spaced ", true])
    assert.notInclude(Object.values(st).map(String).join(" "), "spaced")
    yield* t.sample
    const names = (yield* rowsOf("metrics")).map((r) => r["name"])
    assert.includeMembers(names, ["rss_bytes", "heap_used_bytes", "runs_running", "tasks_needing_attention", "telemetry_outbox_rows"])
    assert.deepStrictEqual([yield* t.test({}), f.inserts[0]?.query], [{ ok: true, error: null }, "INSERT INTO events FORMAT JSONEachRow"])
    f.fail = { status: 404, code: 60 }
    const r = yield* t.test({ url: f.url, user: "other", password: "x" })
    assert.isFalse(r.ok)
    assert.match(r.error ?? "", /telemetry init/)
    yield* t.emit("events", { event: "error", error: "x" })
    yield* t.update({ url: null })
    assert.deepStrictEqual([(yield* outbox).length, (yield* t.status).state], [0, "off"])
    assert.match((yield* Effect.flip(t.update({ url: "http://u:p@host:8123" }))).reason, /own fields/)
    assert.match((yield* Effect.flip(t.update({ url: "http://host:8123/db" }))).reason, /own field/)
    assert.strictEqual((yield* Effect.flip(t.update({ database: "no-dashes" }))).field, "database")
  })

  test("logs tee and platform logger filter by level, profile, and 100/s limit", function* ({ t, task, workTask, sql }) {
    const entries = [
      ["info", "huntaway", "listening"],
      ["warn", "tokens", "purpose=title couldn't keep"],
      ["error", "server", "something failed: boom"],
      ["error", "runs", `task=${task} run=11111111-2222-3333-4444-555555555555: broke`],
      ["error", "runs", `task=${workTask}: broke in /home/me/work`],
      ["warn", "telemetry", "sending to ClickHouse failed"],
    ] as const
    for (const [lvl, mod, msg] of entries) yield* t.log(lvl, mod, msg)
    let got = yield* rowsOf("logs")
    assert.deepStrictEqual(
      got.map((r) => [r["level"], r["module"], r["message"]]),
      entries.slice(1, 4).map(([l, m, msg]) => [l, m, msg]),
    )
    assert.deepStrictEqual([got[2]?.["task_id"], got[2]?.["run_id"]], [task, "11111111-2222-3333-4444-555555555555"])
    yield* t.update({ logs: "info" })
    yield* t.log("info", "huntaway", "listening")
    assert.strictEqual((yield* rowsOf("logs")).at(-1)?.["message"], "listening")
    yield* t.update({ logs: "warn" })
    yield* sql`DELETE FROM telemetry_outbox`
    yield* TestClock.adjust("1 second")
    yield* Effect.logWarning("something odd").pipe(Effect.annotateLogs({ module: "tasks" }))
    yield* Effect.logInfo("just so")
    yield* Effect.logWarning("its own").pipe(Effect.annotateLogs({ module: "telemetry" }))
    yield* t.drainLogs
    const logged = (yield* rowsOf("logs")).map((r) => [r["level"], r["module"], r["message"]])
    assert.deepStrictEqual(logged, [["warn", "tasks", "something odd"]])
    yield* sql`DELETE FROM telemetry_outbox`
    yield* TestClock.adjust("1 second")
    for (let i = 0; i < 150; i++) yield* t.log("warn", "x", `line ${i}`)
    assert.strictEqual((yield* rowsOf("logs")).length, 100)
    yield* TestClock.adjust("1 second")
    yield* t.log("warn", "x", "after")
    got = yield* rowsOf("logs")
    assert.match(String(got[100]?.["message"]), /^50 log lines weren't sent/)
    assert.strictEqual(got[101]?.["message"], "after")
  })

  it.effect("--telemetry-url and beganSince", () =>
    Effect.gen(function* () {
      const f = yield* fakeClickHouse
      yield* TestClock.adjust("1 hour")
      const res = yield* Effect.gen(function* () {
        const t = yield* Telemetry
        yield* t.emit("events", { event: "server_start" })
        yield* t.flush
        const since = (yield* (yield* TelemetryRepo).setting("telemetry_since")) ?? ""
        return { status: yield* t.status, old: yield* t.beganSince("1970-01-01T00:00:00.000Z"), now: yield* t.beganSince(since) }
      }).pipe(Effect.provide(TestPlatform({ telemetryUrl: `${f.url.replace("http://", "http://writer:secret@")}/hosts` })))
      assert.deepStrictEqual([res.status.from, res.status.flag_url, res.old, res.now], ["flag", `${f.url}/hosts`, false, true])
      assert.deepStrictEqual([f.inserts[0]?.params.get("database"), f.inserts[0]?.headers["x-clickhouse-user"]], ["hosts", "writer"])
    }).pipe(Effect.scoped),
  )

  test("agent env and codex overrides respect profile, login config, and agents switch", function* ({ t, task, workTask }) {
    const [fs, identity, dir] = [yield* FileSystem.FileSystem, yield* Identity, yield* tempDir]
    const [claude, codex] = [`${dir}/claude`, `${dir}/codex`]
    yield* fs.makeDirectory(claude, { recursive: true })
    yield* fs.makeDirectory(codex, { recursive: true })
    const runId = RunId.make("run-1")
    const env = new Map(yield* t.claudeEnv(task, runId, claude))
    assert.deepStrictEqual([env.get("CLAUDE_CODE_ENABLE_TELEMETRY"), env.get("OTEL_METRICS_EXPORTER")], ["1", "none"])
    assert.strictEqual(env.get("OTEL_EXPORTER_OTLP_LOGS_HEADERS"), `Authorization=Bearer%20${yield* identity.runSecret(runId)}`)
    assert.match(env.get("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT") ?? "", /^http:\/\/127\.0\.0\.1:\d+\/api\/otlp\/run-1\/v1\/logs$/)
    assert.strictEqual((yield* t.claudeEnv(workTask, RunId.make("run-2"), claude)).length, 0)
    const o = yield* t.codexOverrides(task, runId, codex)
    assert.strictEqual(o.length, 3)
    assert.match(
      o[0] ?? "",
      /^otel\.exporter=\{otlp-http=\{endpoint="http:\/\/127\.0\.0\.1:\d+\/api\/otlp\/run-1\/v1\/logs",protocol="json",headers=\{Authorization="Bearer [0-9a-f]+"\}\}\}$/,
    )
    yield* fs.writeFileString(`${claude}/settings.json`, '{"env":{"OTEL_EXPORTER_OTLP_ENDPOINT":"https://corp"}}')
    yield* fs.writeFileString(`${codex}/config.toml`, 'model = "x"\n\n[otel]\nenvironment = "corp"\n')
    assert.deepStrictEqual([(yield* t.claudeEnv(task, runId, claude)).length, (yield* t.codexOverrides(task, runId, codex)).length], [0, 0])
    yield* fs.writeFileString(`${claude}/settings.json`, "{}")
    assert.strictEqual((yield* t.claudeEnv(task, runId, claude)).length, 8)
    yield* t.update({ agents: false })
    assert.strictEqual((yield* t.claudeEnv(task, runId, claude)).length, 0)
  })
})

const e = (status: number, code: number | null) => new ClickHouseError({ reason: "", status, code })

describe("ClickHouse", () => {
  it("urls split into login and database, and errors are classed", () => {
    assert.deepStrictEqual(Result.getOrUndefined(splitUrl("http://a%40b:p%3Aw@host:8123/db/")), {
      url: "http://host:8123",
      user: "a@b",
      password: "p:w",
      database: "db",
    })
    assert.deepStrictEqual(Result.getOrUndefined(splitUrl("https://host")), { url: "https://host", user: "", password: "", database: null })
    assert.isTrue(Result.isFailure(splitUrl("ftp://x")))
    const errCases: ReadonlyArray<readonly [number, number]> = [
      [403, 516],
      [404, 115],
      [400, 62],
      [503, 0],
      [429, 0],
    ]
    assert.deepStrictEqual(
      errCases.map(([s, c]) => setupError(e(s, c))),
      [true, true, true, false, false],
    )
    assert.deepStrictEqual([badRows(e(400, 27)), badRows(e(503, 0)), statements(SCHEMA).length], [true, false, TABLES.length])
    assert.deepStrictEqual(stringMap({ a: 1, b: "", c: null, d: { e: true }, f: false }), { a: "1", d: '{"e":true}', f: "false" })
  })
})
