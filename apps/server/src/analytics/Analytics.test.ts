import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Analytics, classify, clip, MERGE_PREFIX, parseTs, START_TEXT, TEXT_LIMIT } from "./Analytics.ts"

const [AT, DAY1, DAY2, DAY3] = ["2026-09-01T00:00:00.000Z", "2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z", "2026-10-03T00:00:00.000Z"]
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)
type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(TestBoard())))
const q = (v: string | null | undefined) => (v === undefined || v === null ? "NULL" : `'${v}'`)
const seed = (...stmts: ReadonlyArray<string>) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => Effect.forEach(stmts, (s) => sql.unsafe(s), { concurrency: 1 })).pipe(Effect.orDie)

const profile = (id: string, configs: ReadonlyArray<string> = [], at = AT) =>
  `INSERT INTO profiles (id, name, claude_config_ids, created_at) VALUES ('${id}', '${id}', '[${configs.map((c) => `"${c}"`).join(",")}]', '${at}')`
const task = (id: string, pid: string, e: { kind?: string; parent?: string; project?: string; number?: number; createdBy?: string; type?: string } = {}) =>
  `INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, parent_id, created_by, task_type, last_activity_at, created_at, updated_at) VALUES ('${id}', '${pid}', ${q(e.project)}, '${e.kind ?? "task"}', ${e.number ?? 1}, 'Task ${id}', 'in_review', ${q(e.parent)}, ${q(e.createdBy)}, ${q(e.type)}, '${AT}', '${AT}', '${AT}')`
const userMsg = (tid: string, pos: number, text: string, at: string, meta: string | null = null) =>
  `INSERT INTO thread_items (task_id, id, pos, type, data, meta, created_at, updated_at) VALUES ('${tid}', 'u${pos}', ${pos}, 'user_message', '{"id":"u${pos}","type":"user_message","text":"${text}"}', ${q(meta)}, '${at}', '${at}')`
const runRow = (id: string, tid: string, kind: string, created: string, ended: string | null, counted: string | null = created) =>
  `INSERT INTO runs (id, task_id, kind, status, created_at, ended_at, usage_at) VALUES ('${id}', '${tid}', '${kind}', 'exited', '${created}', ${q(ended)}, ${q(counted)})`
const usage = (runId: string, model: string, output: number) =>
  `INSERT INTO token_usage (run_id, model, runtime, output_tokens, cost_usd) VALUES ('${runId}', '${model}', 'claude', ${output}, 0.5)`
const review = (tid: string, thread: string, round: string, at: string, verdict: string, serious: number, label: string, runId: string | null = null) =>
  `INSERT INTO review_stats (task_id, thread_id, round, run_id, at, verdict, serious, minor, label) VALUES ('${tid}', '${thread}', '${round}', ${q(runId)}, '${at}', '${verdict}', ${serious}, 0, '${label}')`
const callUsage = (at: string, purpose: string, col: string, val: string) =>
  `INSERT INTO call_usage (at, purpose, ${col}, model, runtime) VALUES ('${at}', '${purpose}', '${val}', 'haiku', 'claude')`
const at = (h: number) => `2026-10-01T${String(h).padStart(2, "0")}:00:00.000Z`

describe("Analytics", () => {
  it("classifies user messages and clips long prompts", () => {
    const msgs = [
      [{ text: "fix the bug" }, "prompt"],
      [{ text: START_TEXT, auto: true }, "start"],
      [{ text: "Plan first.", auto: true, start: true }, "start"],
      [{ text: `${MERGE_PREFIX}. Merge branch \`x\``, auto: true }, "merge"],
      [{ text: "Address the review", auto: true }, null],
      [{ text: "please rebase", from_agent: true }, null],
    ] as const
    for (const [m, want] of msgs) is(classify(m), want)
    eq([clip("short"), Array.from(clip("é".repeat(TEXT_LIMIT + 5))).length], ["short", TEXT_LIMIT + 1])
    is(parseTs("2026-10-01T10:00:00+02:00"), "2026-10-01T08:00:00.000Z")
    is(parseTs("2026-10-01 10:00:00.123456z"), "2026-10-01T10:00:00.123Z")
    is(parseTs("yesterday"), null)
  })

  test("reports a profile's activity in range, a review thread's for the task it reviews", function* () {
    yield* seed(
      profile("me"),
      profile("other"),
      "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('p1', 'me', 'Proj', 'PRJ', '/x', '/x', '/x', '2026-01-01T00:00:00.000Z')",
      task("t1", "me", { project: "p1" }),
      task("r1", "me", { kind: "review", parent: "t1", project: "p1", number: 0 }),
      task("x1", "other"),
      userMsg("t1", 0, "Start working on this task.", at(9), '{"auto":true}'),
      userMsg("t1", 1, "looks good", at(10)),
      userMsg("r1", 0, "why?", at(11)),
      userMsg("t1", 3, "too late", DAY2),
      userMsg("x1", 0, "someone else", at(10)),
      runRow("a", "t1", "prompt", "2026-09-30T23:50:00.000Z", "2026-10-01T00:10:00.000Z"),
      runRow("b", "r1", "review", at(12), null),
      runRow("c", "t1", "prompt", "2026-09-30T20:00:00.000Z", "2026-09-30T21:00:00.000Z"),
    )
    const analytics = yield* Analytics
    const r = yield* analytics.report(ProfileId.make("me"), DAY1, DAY2)
    eq(
      r.events.map((e) => `${e.kind}:${e.task_id}:${e.text}`),
      ["start:t1:", "prompt:t1:looks good", "prompt:t1:why?"],
    )
    eq([r.runs.map((x) => `${x.task_id}:${x.kind}`), r.tasks.length, r.projects.length], [["t1:prompt", "t1:review"], 1, 1])
    is((yield* Effect.flip(analytics.report(ProfileId.make("me"), "now", DAY2)))._tag, "Invalid")
    is((yield* Effect.flip(analytics.report(ProfileId.make("nobody"), "2026-10-01T00:00:00Z", "2026-10-02T00:00:00Z")))._tag, "NotFound")
  })

  test("reports tokens, reviews and follow-ups", function* () {
    const runs = [
      ["r1", "child", "prompt", at(1), "opus", 100],
      ["r2", "child", "prompt", at(2), "haiku", 300],
      ["r3", "child", "prompt", at(3), "opus", 250],
      ["rv", "thread", "review", at(4), "gpt", 50],
      ["r4", "child", "prompt", AT, "opus", 1],
      ["r5", "theirs", "prompt", at(1), "opus", 1],
    ] as const
    yield* seed(
      profile("p"),
      profile("o"),
      task("child", "p"),
      task("thread", "p", { kind: "review", parent: "child", number: 0 }),
      task("follow", "p", { createdBy: "child", number: 2 }),
      task("theirs", "o"),
      ...runs.flatMap(([id, tid, kind, t, m, out]) => [runRow(id, tid, kind, t, null), usage(id, m, out)]),
      runRow("r0", "child", "prompt", at(5), null, null),
      review("child", "thread", at(4), "2026-10-01T04:30:00.000Z", "issues", 2, "Codex · gpt", "rv"),
    )
    const r = yield* (yield* Analytics).tokenStats(ProfileId.make("p"), DAY1, DAY2)
    eq([r.usage.length, r.pending, r.reviews.map((v) => `${v.serious}:${v.minor}:${v.model}:${v.task_model}:${v.round}`)], [4, 1, ["2:0:gpt:opus:1"]])
    eq(
      [
        r.follow_ups.map((f) => `${f.task_id}:${f.created_by}`),
        r.tasks.find((t) => t.id === "child")?.model,
        r.tasks.find((t) => t.id === "thread")?.parent_id,
      ],
      [["follow:child"], "opus", "child"],
    )
    const ids = r.tasks.map((t) => t.id)
    for (const t of ["child", "thread", "follow"]) assert.include(ids, t)
    assert.notInclude(ids, "theirs")
  })

  test("review rounds are numbered from the task's first, whatever the range", function* () {
    yield* seed(
      profile("p"),
      task("t", "p"),
      review("t", "A", at(10), "2026-10-01T10:05:00.000Z", "issues", 2, "A"),
      review("t", "B", at(10), "2026-10-01T10:06:00.000Z", "pass", 0, "B"),
      review("t", "A", "2026-10-02T09:00:00.000Z", "2026-10-02T09:05:00.000Z", "pass", 0, "A"),
      review("t", "B", "2026-10-02T09:00:00.000Z", "2026-10-02T09:06:00.000Z", "issues", 1, "B"),
      review("t", "C", "2026-10-02T12:00:00.000Z", "2026-10-02T12:05:00.000Z", "issues", 1, "C"),
      review("t", "B", "2026-10-02T12:01:00.000Z", "2026-10-02T12:03:00.000Z", "issues", 1, "B"),
    )
    const r = yield* (yield* Analytics).tokenStats(ProfileId.make("p"), DAY2, DAY3)
    eq(
      r.reviews.map((v) => `${v.label}:${v.round}`),
      ["A:2", "B:2", "B:4", "C:3"],
    )
    eq(
      r.rounds.map((x) => `${x.round}:${x.verdict}:${x.serious}:${x.reviewers}`),
      ["1:issues:2:2", "2:issues:1:2", "3:issues:1:1", "4:issues:1:1"],
    )
  })

  test("the token report has which cache writes went to where it's known", function* () {
    const cache = (id: string, h: number, rt: string, split: string) => [
      runRow(id, "t", "prompt", at(h), null),
      `INSERT INTO token_usage (run_id, model, runtime, input_tokens, cache_read_tokens, cache_write_tokens, cache_write_1h_tokens, cache_write_5m_tokens) VALUES ('${id}', 'm', '${rt}', 10, 80, 10, ${split})`,
    ]
    yield* seed(
      profile("p"),
      task("t", "p"),
      ...cache("a", 1, "claude", "7, 3"),
      ...cache("b", 2, "claude", "NULL, NULL"),
      ...cache("c", 3, "codex", "NULL, NULL"),
      `INSERT INTO call_usage (at, purpose, task_id, model, runtime, cache_write_tokens, cache_write_1h_tokens, cache_write_5m_tokens) VALUES ('${at(4)}', 'title', 't', 'haiku', 'claude', 5, 0, 5)`,
    )
    const r = yield* (yield* Analytics).tokenStats(ProfileId.make("p"), DAY1, DAY2)
    eq(
      r.usage.map((u) => `${u.runtime}:${u.cache_read_tokens}:${u.cache_write_tokens}:${u.cache_write_1h_tokens}:${u.cache_write_5m_tokens}`),
      ["claude:80:10:7:3", "claude:80:10:null:null", "codex:80:10:null:null", "claude:0:5:0:5"],
    )
  })

  test("each profile's reports split the board's data, so All is their sum", function* () {
    const [sql, analytics] = [yield* SqlClient.SqlClient, yield* Analytics]
    const stmts = [profile("personal", ["cfg-a"]), profile("work", ["cfg-b"])]
    let h = 0
    for (const p of ["personal", "work"]) {
      stmts.push(
        task(`${p}-task`, p),
        task(`${p}-review`, p, { kind: "review", parent: `${p}-task`, number: 0 }),
        task(`${p}-assistant`, p, { type: "assistant" }),
      )
      for (const t of [`${p}-task`, `${p}-review`, `${p}-assistant`]) {
        const when = at(++h)
        stmts.push(
          userMsg(t, 0, "go", when),
          runRow(`${t}-run`, t, t.endsWith("review") ? "review" : "prompt", when, when),
          usage(`${t}-run`, "m", 10),
          `INSERT INTO context_stats (task_id, run_id, kind, at, tokens) VALUES ('${t}', '${t}-run', 'turn', '${when}', 100)`,
        )
      }
      stmts.push(callUsage(at(++h), "title", "task_id", `${p}-task`), callUsage(at(++h), "window", "config_id", p === "personal" ? "cfg-a" : "cfg-b"))
    }
    yield* seed(...stmts, callUsage(at(++h), "window", "config_id", "gone"))
    const ofProfile = (p: string) =>
      Effect.all(
        {
          activity: analytics.report(ProfileId.make(p), DAY1, DAY2),
          context: analytics.contextStats(ProfileId.make(p), DAY1, DAY2),
          tokens: analytics.tokenStats(ProfileId.make(p), DAY1, DAY2),
        },
        { concurrency: 1 },
      )
    const [mine, theirs] = [yield* ofProfile("personal"), yield* ofProfile("work")]
    type R = typeof mine
    const checkSplit = (what: string, rows: (r: R) => ReadonlyArray<string>, query: string) =>
      sql.unsafe<{ readonly n: number }>(query, [DAY1, DAY2]).pipe(
        Effect.orDie,
        Effect.map((rs) => {
          const [a, b] = [rows(mine), rows(theirs)]
          is(a.length + b.length, rs[0]?.n ?? 0, `${what}: every row is in a profile's report`)
          assert.isTrue(a.length > 0 && b.length > 0, `${what}: both profiles have some`)
          eq(
            a.filter((x) => b.includes(x)),
            [],
            `${what}: no row is in both`,
          )
        }),
      )
    yield* checkSplit(
      "usage",
      (r) => r.tokens.usage.map((u) => `${u.run_id ?? u.call_id ?? u.kind}@${u.at}`),
      "SELECT (SELECT COUNT(*) FROM token_usage) + (SELECT COUNT(*) FROM call_usage WHERE at >= ? AND at < ?) AS n",
    )
    yield* checkSplit(
      "events",
      (r) => r.activity.events.map((e) => `${e.task_id}@${e.at}`),
      "SELECT COUNT(*) AS n FROM thread_items WHERE created_at >= ? AND created_at < ?",
    )
    yield* checkSplit(
      "runs",
      (r) => r.activity.runs.map((x) => `${x.task_id}@${x.started_at}`),
      "SELECT COUNT(*) AS n FROM runs WHERE created_at >= ? AND created_at < ?",
    )
    yield* checkSplit("turns", (r) => r.context.stats.map((x) => `${x.task_id}@${x.at}`), "SELECT COUNT(*) AS n FROM context_stats WHERE at >= ? AND at < ?")
    is(mine.tokens.usage.filter((u) => u.kind === "window").length, 2)
    for (const [r, p] of [
      [mine, "personal"],
      [theirs, "work"],
    ] as const) {
      for (const t of [...r.activity.tasks, ...r.context.tasks, ...r.tokens.tasks]) assert.isTrue(t.id.startsWith(p), `${t.id} is ${p}'s`)
    }
  })

  test("the first profile is the first added, even when profiles were made in the same millisecond", function* () {
    yield* seed(
      profile("zz-first", ["cfg-a"]),
      profile("aa-second", ["cfg-a"]),
      callUsage(DAY1, "window", "config_id", "cfg-a"),
      callUsage(at(1), "window", "config_id", "gone"),
    )
    const analytics = yield* Analytics
    const windows = (id: string) => Effect.map(analytics.tokenStats(ProfileId.make(id), DAY1, DAY2), (r) => r.usage.filter((u) => u.kind === "window").length)
    eq([yield* windows("zz-first"), yield* windows("aa-second")], [2, 0])
  })
})
