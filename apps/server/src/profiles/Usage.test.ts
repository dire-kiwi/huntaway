import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Option, Ref, Schema } from "effect"
import type { Scope } from "effect"
import { HttpClient, HttpClientResponse } from "effect/http"
import type { HttpClientRequest } from "effect/http"
import { TestClock } from "effect/testing"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import type { UsageAccount, UsageLimit } from "@huntaway/contracts"
import { tempDir, TestPlatform } from "@huntaway/testing"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigRepo } from "./AgentConfigRepo.ts"
import { Usage } from "./Usage.ts"
import { field, isResetDue, mergeLimits, parseLimits, poolLimits, rfc3339, timestamp } from "./usage/limits.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const USAGE_URL = "https://api.anthropic.com/api/oauth/usage"
const NOW = 1_794_441_600_000
const NOW_SECS = NOW / 1000
const Json = Schema.fromJsonString(Schema.Unknown)
const json = (v: unknown) => Schema.encodeEffect(Json)(v).pipe(Effect.orDie)
const parse = (t: string) => Effect.asSome(Schema.decodeEffect(Json)(t)).pipe(Effect.orElseSucceed(() => Option.none<unknown>()))

type Seen = { readonly method: string; readonly url: string; readonly authorization: string | undefined; readonly body: unknown }
const fakeHttp = (answer: (req: Seen) => Effect.Effect<readonly [number, unknown]>, seen: Ref.Ref<ReadonlyArray<Seen>>) =>
  HttpClient.make((request: HttpClientRequest.HttpClientRequest, url) =>
    Effect.gen(function* () {
      const text = request.body._tag === "Uint8Array" ? new TextDecoder().decode(request.body.body) : ""
      const req: Seen = {
        method: request.method,
        url: url.toString(),
        authorization: request.headers["authorization"],
        body: text === "" ? null : Option.getOrNull(yield* parse(text)),
      }
      yield* Ref.update(seen, (s) => [...s, req])
      const [status, out] = yield* answer(req)
      return HttpClientResponse.fromWeb(request, new Response(yield* json(out), { status, headers: { "content-type": "application/json" } }))
    }),
  )
const noNetwork = (seen: Ref.Ref<ReadonlyArray<Seen>>) => fakeHttp(() => Effect.succeed([599, { error: "no network in tests" }] as const), seen)

const proxyAnswers =
  (key: string) =>
  (r: Seen): Effect.Effect<readonly [number, unknown]> =>
    Effect.gen(function* () {
      if (r.authorization !== `Bearer ${key}`) return [401, { error: "invalid management key" }] as const
      if (r.method === "GET" && r.url === "http://proxy.test/v8/management/credentials") {
        const files = [
          { auth_index: "a1", provider: "claude", email: "one@example.com", name: "claude-one.json", disabled: false },
          { auth_index: 2, provider: "claude", name: "claude-two.json", unavailable: true, status_message: "cooling down" },
          { auth_index: "c1", provider: "codex", email: "codex@example.com" },
          { auth_index: "d1", provider: "claude", email: "off@example.com", disabled: true },
        ]
        return [200, { files }] as const
      }
      if (r.method === "POST" && r.url === "http://proxy.test/v8/management/requests/api-call") {
        const usage = { five_hour: { utilization: 40.0, resets_at: "2026-11-04T10:00:00Z" }, seven_day: { utilization: 10.0, resets_at: null } }
        const body =
          field(r.body, "auth_index") === "a1"
            ? { status_code: 200, header: {}, body: yield* json(usage) }
            : { status_code: 401, header: {}, body: yield* json({ error: { message: "token expired" } }) }
        return [200, body] as const
      }
      return [404, {}] as const
    })

type UsageEnv = Usage | AgentConfigRepo | Db | Events | FileSystem.FileSystem | Scope.Scope
const usageTest = <A>(
  name: string,
  f: (seen: Ref.Ref<ReadonlyArray<Seen>>) => Generator<Effect.Effect<unknown, object | string | void, UsageEnv>, A, never>,
  http: (seen: Ref.Ref<ReadonlyArray<Seen>>) => HttpClient.HttpClient = noNetwork,
) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const seen = yield* Ref.make<ReadonlyArray<Seen>>([])
      yield* TestClock.setTime(NOW)
      const layer = Usage.layer.pipe(
        Layer.provideMerge(AgentConfigRepo.layer),
        Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, http(seen))),
        Layer.provideMerge(TestPlatform()),
      )
      return yield* Effect.gen(() => f(seen)).pipe(Effect.provide(layer))
    }).pipe(Effect.scoped),
  )

let made = 0
const cfgBase = { config_dir: "", created_at: "2026-01-01T00:00:00.000Z", agent: "claude", command: null, api_url: null, api_key: null, management_key: null }
const config = (
  c: {
    readonly name?: string
    readonly config_dir?: string
    readonly show_usage?: boolean
    readonly agent?: "claude" | "acp"
    readonly command?: string
    readonly api_url?: string | null
    readonly api_key?: string | null
    readonly management_key?: string | null
  } = {},
) =>
  Effect.flatMap(Db, ({ sql }) => {
    const id = AgentConfigId.make(`cfg-${++made}`)
    const row = { ...cfgBase, id, name: id, ...c, show_usage: c.show_usage === true ? 1 : 0 }
    return Effect.as(sql`INSERT INTO agent_configs ${sql.insert(row)}`, id)
  }).pipe(Effect.orDie)

const setKey = (id: AgentConfigId, key: string) =>
  Effect.flatMap(Db, ({ sql }) => sql`UPDATE agent_configs SET management_key = ${key} WHERE id = ${id}`).pipe(Effect.orDie)
const acct = (limits: Array<UsageLimit>): UsageAccount => ({ name: "a", limits, error: null })
const lim = (id: string, percent: number, r: string | null): UsageLimit => ({ id, label: id, percent, resets_at: r ? Timestamp.make(r) : null })
const got = (id: AgentConfigId) =>
  Effect.flatMap(Usage, (u) => u.get(id)).pipe(
    Effect.filterOrElse(
      (u) => u !== null,
      () => Effect.die("no usage kept"),
    ),
  )
const fmt = (limits: ReadonlyArray<UsageLimit> | undefined) => limits?.map((l) => `${l.id}=${l.percent}`)

describe("usage limits", () => {
  it("parses the limits list", () => {
    const l = parseLimits({
      five_hour: { utilization: 14.0, resets_at: "2026-10-23T12:39:59Z" },
      limits: [
        { kind: "session", group: "session", percent: 14, resets_at: "2026-10-23T12:39:59Z", scope: null },
        { kind: "weekly_all", group: "weekly", percent: 67, resets_at: "2026-10-24T02:59:59Z", scope: null },
        { kind: "weekly_scoped", group: "weekly", percent: 0, resets_at: null, scope: { model: { display_name: "Fable" } } },
      ],
    })
    eq(
      l.map((x) => x.id),
      ["session", "weekly", "weekly:fable"],
    )
    eq([l[1]?.percent, l[2]?.label], [67.0, "Weekly · Fable"])
  })
  it("parses the window fields", () => {
    const l = parseLimits({ five_hour: { utilization: 14.0, resets_at: "x" }, seven_day: { utilization: 67.0 }, seven_day_opus: null })
    eq([l.length, l[0]?.id, l[1]?.resets_at], [2, "session", null])
  })
  it("a pool's limits are those of the account that resets first, unless it has used none", () => {
    const accounts = [
      acct([lim("session", 100.0, "2026-11-04T10:00:00Z"), lim("weekly", 40.0, "2026-11-09T00:00:00Z"), lim("weekly:sonnet", 0, null)]),
      acct([lim("session", 30.0, "2026-11-04T08:30:00+00:00"), lim("weekly", 20.0, null), lim("weekly:opus", 5.0, null)]),
      acct([lim("session", 0, "2026-11-04T07:00:00Z"), lim("weekly", 60.0, "2026-11-06T00:00:00Z"), lim("weekly:sonnet", 0, "2026-11-08T00:00:00Z")]),
      { name: "b", limits: [], error: "no" },
    ]
    eq(poolLimits(accounts), [
      lim("session", 30.0, "2026-11-04T08:30:00+00:00"),
      lim("weekly", 60.0, "2026-11-06T00:00:00Z"),
      lim("weekly:sonnet", 0, "2026-11-08T00:00:00Z"),
      lim("weekly:opus", 5.0, null),
    ])
    eq(poolLimits([]), [])
  })
  it("a reset is due a minute after", () => {
    eq([isResetDue(rfc3339(NOW_SECS + 60), NOW), isResetDue(rfc3339(NOW_SECS - 30), NOW), isResetDue(rfc3339(NOW_SECS - 61), NOW)], [false, false, true])
  })
  it("merge keeps unmentioned limits", () => {
    const merged = mergeLimits([lim("weekly:fable", 3.0, null), lim("session", 10.0, null)], [lim("weekly", 50.0, null), lim("session", 12.0, null)])
    eq(merged, [lim("session", 12.0, null), lim("weekly", 50.0, null), lim("weekly:fable", 3.0, null)])
  })
})

describe("Usage", () => {
  usageTest("lists only configs that show their usage", function* (seen) {
    const [usage, events, dir] = [yield* Usage, yield* Events, `${yield* tempDir}/claude`]
    const [off, on] = [yield* config({ config_dir: dir }), yield* config({ config_dir: dir, show_usage: true })]
    const acp = yield* config({ config_dir: dir, show_usage: true, agent: "acp", command: "my-agent --acp" })
    const seq = yield* events.seq
    const listed = yield* usage.list(false)
    eq([listed.length, listed[0]?.config_id], [1, on])
    assert.isTrue(listed[0]?.error?.startsWith("No Claude login"), listed[0]?.error ?? "")
    eq([yield* usage.get(off), yield* usage.get(acp), yield* usage.refresh(acp)], [null, null, false])
    eq(yield* Ref.get(seen), [])
    const told = yield* events.seq
    is(told, seq + 1)
    yield* TestClock.adjust("30 seconds")
    yield* usage.list(true)
    is(yield* events.seq, told)
    eq(
      (yield* usage.snapshot).map((u) => u.config_id),
      [on],
    )
  })
  usageTest("HE-150: asks the agents area's reader for an Antigravity config's limits, and keeps its order", function* () {
    const usage = yield* Usage
    const agy = yield* config({ show_usage: true, agent: "acp" })
    is((yield* usage.list(false))[0]?.error, "Antigravity's usage can't be read here")
    const limits = [lim("gemini-5h", 5.6, null), lim("gemini-weekly", 1.4, null), lim("3p-5h", 0, null)]
    yield* usage.provideLimits("acp", () => Effect.succeed({ plan: null, limits }))
    is(yield* usage.refresh(agy), true)
    const first = yield* usage.get(agy)
    eq([first?.limits, first?.error], [limits, null])
    yield* usage.provideLimits("acp", () => Effect.fail({ reason: "signed out" }))
    is(yield* usage.refresh(agy), false)
    const after = yield* usage.get(agy)
    eq([after?.limits, after?.error], [limits, "signed out"])
  })
  usageTest(
    "reads a login's usage from Anthropic's endpoint, a few minutes apart, and never refreshes the login",
    function* (seen) {
      const [usage, fs, dir] = [yield* Usage, yield* FileSystem.FileSystem, yield* tempDir]
      const login = (expiresAt: number) =>
        Effect.flatMap(json({ claudeAiOauth: { accessToken: "tok", refreshToken: "r", expiresAt, subscriptionType: "max" } }), (t) =>
          fs.writeFileString(`${dir}/.credentials.json`, t),
        ).pipe(Effect.orDie)
      yield* login(NOW + 3_600_000)
      const id = yield* config({ config_dir: dir, show_usage: true })
      const seq = yield* (yield* Events).seq
      const [first] = yield* usage.list(false)
      eq([first?.plan, first?.error], ["max", null])
      eq(fmt(first?.limits), ["session=14", "weekly=67"])
      eq(
        (yield* Ref.get(seen)).map((r) => `${r.method} ${r.url} ${r.authorization}`),
        [`GET ${USAGE_URL} Bearer tok`],
      )
      assert.isAbove(yield* (yield* Events).seq, seq)
      const hits = Effect.map(Ref.get(seen), (s) => s.length)
      yield* usage.list(true)
      is(yield* hits, 1)
      yield* TestClock.adjust("30 seconds")
      yield* usage.list(false)
      is(yield* hits, 1)
      yield* usage.list(true)
      is(yield* hits, 2)
      yield* TestClock.adjust("4 minutes")
      yield* usage.list(false)
      is(yield* hits, 3)
      yield* login(NOW)
      is(yield* usage.refresh(id), false)
      const u = yield* got(id)
      eq([u.error, u.limits.length, yield* hits], ["Login expired; it refreshes on this config's next agent run", 2, 3])
    },
    (seen) =>
      fakeHttp((r) => {
        const okBody = {
          limits: [
            { kind: "session", group: "session", percent: 14, resets_at: "2026-11-12T03:00:00Z", scope: null },
            { kind: "weekly_all", group: "weekly", percent: 67, resets_at: null, scope: null },
          ],
        }
        return Effect.succeed(
          r.url === USAGE_URL && r.authorization === "Bearer tok" ? ([200, okBody] as const) : ([401, { error: { message: "bad token" } }] as const),
        )
      }, seen),
  )
  usageTest("a refused run marks its config out until the reset", function* () {
    const [usage, events, c, d] = [yield* Usage, yield* Events, yield* config(), yield* config()]
    const soon = NOW_SECS + 600
    const ev = (status: string) => ({
      type: "rate_limit_event",
      rate_limit_info: { status, resetsAt: soon, unifiedWindows: { five_hour: { utilization: 1, resetsAt: soon } } },
    })
    yield* usage.onRateLimit(c, ev("allowed_warning"))
    is(yield* usage.outUntil(c), null)
    const seq = yield* events.seq
    yield* usage.onRateLimit(c, ev("rejected"))
    eq([yield* usage.outUntil(c), (yield* got(c)).limits[0]?.percent], [timestamp(soon), 100.0])
    assert.isAbove(yield* events.seq, seq)
    yield* usage.onRateLimit(c, ev("allowed"))
    is(yield* usage.outUntil(c), null)
    yield* usage.onRateLimit(c, ev("rejected"))
    const overage = { rate_limit_info: { status: "rejected", resetsAt: soon, overageStatus: "allowed", isUsingOverage: true } }
    yield* usage.onRateLimit(c, overage)
    yield* usage.onRateLimit(d, overage)
    eq([yield* usage.outUntil(c), yield* usage.outUntil(d)], [null, null])
    yield* usage.onRateLimit(d, { rate_limit_info: { status: "rejected", resetsAt: soon, overageStatus: "allowed_warning" } })
    yield* usage.onRateLimit(c, { rate_limit_info: { status: "rejected", resetsAt: soon - 1200 } })
    eq([yield* usage.outUntil(d), yield* usage.outUntil(c)], [null, null])
    yield* usage.onRateLimit(c, ev("rejected"))
    yield* TestClock.adjust("10 minutes")
    is(yield* usage.outUntil(c), null)
    const [x, y, later] = [AgentConfigId.make("x"), AgentConfigId.make("y"), NOW_SECS + 1200]
    yield* usage.setLimits(
      x,
      [lim("session", 100.0, rfc3339(later)), lim("weekly", 100.0, rfc3339(later + 60)), lim("weekly:x", 50.0, rfc3339(later + 999))],
      null,
    )
    yield* usage.codexRefused(x)
    yield* usage.setLimits(y, [lim("session", 50.0, rfc3339(later))], null)
    yield* usage.codexRefused(y)
    eq([yield* usage.outUntil(x), yield* usage.outUntil(y)], [timestamp(later + 60), null])
  })
  usageTest("a proxied run's rate limits only mark it out", function* () {
    const usage = yield* Usage
    const p = yield* config({ api_url: "http://proxy.test", api_key: "k" })
    const soon = NOW_SECS + 600
    yield* usage.setLimits(p, [{ id: "session", label: "Session", percent: 20.0, resets_at: null }], null)
    const ev = (status: string) => ({ rate_limit_info: { status, resetsAt: soon, unifiedWindows: { five_hour: { utilization: 0.9, resetsAt: soon } } } })
    yield* usage.onRateLimit(p, ev("allowed"))
    is((yield* got(p)).limits[0]?.percent, 20.0)
    yield* usage.onRateLimit(p, ev("rejected"))
    eq([yield* usage.outUntil(p), (yield* got(p)).limits[0]?.percent], [timestamp(soon), 20.0])
    yield* usage.onRateLimit(p, ev("allowed"))
    is(yield* usage.outUntil(p), null)
  })
  usageTest(
    "a proxy config's usage is its Claude accounts'",
    function* (seen) {
      const usage = yield* Usage
      const id = yield* config({ name: "pool", show_usage: true, api_url: "http://proxy.test/", api_key: "k" })
      is(yield* usage.refresh(id), false)
      has((yield* got(id)).error ?? "", "management key")
      yield* setKey(id, "nope")
      is(yield* usage.refresh(id), false)
      has((yield* got(id)).error ?? "", "401")
      yield* setKey(id, "mk")
      yield* Ref.set(seen, [])
      is(yield* usage.refresh(id), true)
      const u = yield* got(id)
      const accounts = u.accounts ?? []
      eq([u.error, u.plan, accounts[1]?.error], [null, "2 accounts", "Usage request failed (401): token expired"])
      eq(
        accounts.map((a) => a.name),
        ["one@example.com", "claude-two.json"],
      )
      eq([fmt(accounts[0]?.limits), accounts[1]?.limits, fmt(u.limits)], [["session=40", "weekly=10"], [], ["session=40", "weekly=10"]])
      const calls = (yield* Ref.get(seen)).filter((r) => r.method === "POST")
      eq([calls.length, field(calls[0]?.body, "url"), field(field(calls[0]?.body, "header"), "Authorization")], [2, USAGE_URL, "Bearer $TOKEN$"])
      eq(
        calls.map((b) => String(field(b.body, "auth_index"))).toSorted((a, b) => a.localeCompare(b)),
        ["2", "a1"],
      )
    },
    (seen) => fakeHttp(proxyAnswers("mk"), seen),
  )
  usageTest(
    "a config whose settings.json uses a proxy gets its usage from it",
    function* (seen) {
      const [usage, fs, dir] = [yield* Usage, yield* FileSystem.FileSystem, yield* tempDir]
      const text = yield* json({ env: { ANTHROPIC_BASE_URL: "http://proxy.test", ANTHROPIC_AUTH_TOKEN: "k" } })
      yield* fs.writeFileString(`${dir}/settings.json`, text).pipe(Effect.orDie)
      const id = yield* config({ name: "personal", config_dir: dir, show_usage: true })
      is(yield* usage.refresh(id), false)
      has((yield* got(id)).error ?? "", "management key")
      yield* setKey(id, "mk")
      is(yield* usage.refresh(id), true)
      const u = yield* got(id)
      eq([u.plan, (yield* Ref.get(seen)).filter((r) => r.method === "POST").length], ["2 accounts", 2])
      eq(fmt(u.limits), ["session=40", "weekly=10"])
    },
    (seen) => fakeHttp(proxyAnswers("mk"), seen),
  )
})
