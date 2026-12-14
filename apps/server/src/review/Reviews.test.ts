import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, FileSystem, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId, ProjectId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { ChangeSummary, Item, Review, Reviewer, Task } from "@huntaway/contracts"
import { fakeAgent, git, gitRepo, TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { Checkpoints } from "../git/Checkpoints.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { toJson } from "../platform/columns.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { RunEnds } from "../runs/RunEnds.ts"
import { RunOutput } from "../runs/RunOutput.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { failureText } from "./model.ts"
import { ReviewRepo } from "./ReviewRepo.ts"
import { Reviews } from "./Reviews.ts"
import { Summaries } from "./Summaries.ts"

const [AT, PROJECT, TASK] = [Timestamp.make("2026-11-12T00:00:00.000Z"), ProjectId.make("pr"), TaskId.make("t1")]
const Json = Schema.fromJsonString(Schema.Unknown)
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)
const patch = <T extends object>(a: T, b: Partial<T>): T => Object.assign({}, a, b)

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const run = <A, E>(effect: Effect.Effect<A, E, Env>, config: Partial<ServerConfigShape> = {}) => effect.pipe(Effect.scoped, Effect.provide(TestBoard(config)))
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>, config: Partial<ServerConfigShape> = {}) =>
  it.effect(name, () => run(Effect.gen(f), config))
const R = (r: Partial<Reviewer>): Reviewer => ({ claude_config_id: null, model: null, effort: null, ...r })

const encodeCols = (columns: Readonly<Record<string, unknown>>) =>
  Effect.gen(function* () {
    const row: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(columns)) row[k] = v !== null && typeof v === "object" ? yield* toJson(v) : v
    return row
  }).pipe(Effect.orDie)

const reviewable = (options: { readonly project?: Readonly<Record<string, unknown>>; readonly elsewhere?: boolean; readonly status?: Task["status"] } = {}) =>
  Effect.gen(function* () {
    const [sql, dir] = [yield* SqlClient.SqlClient, yield* gitRepo]
    yield* git(dir, ["checkout", "-q", "-b", "ia/x"])
    if (options.elsewhere !== true) yield* git(dir, ["commit", "-q", "--allow-empty", "-m", "work"])
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    const projCols = options.project === undefined ? {} : yield* encodeCols(options.project)
    yield* sql`INSERT INTO projects ${sql.insert({ id: PROJECT, profile_id: "p", name: "x", key: "X", repo_path: dir, scratch_path: `${dir}/.s`, worktrees_root: `${dir}/.w`, base_branch: "main", created_at: AT, ...projCols })}`
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, number, title, status, use_worktree, worktree_state, worktree_path, branch, last_activity_at, created_at, updated_at) VALUES (${TASK}, 'p', ${PROJECT}, 1, 'Fix it', ${options.status ?? "in_review"}, 1, 'ready', ${dir}, 'ia/x', ${AT}, ${AT}, ${AT})`
    return dir
  }).pipe(Effect.orDie)

const updateRow = (table: "projects" | "tasks", id: string, columns: Readonly<Record<string, unknown>>) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) =>
    Effect.flatMap(encodeCols(columns), (row) => sql`UPDATE ${sql(table)} SET ${sql.update(row)} WHERE id = ${id}`),
  ).pipe(Effect.orDie, Effect.asVoid)
const setProject = (columns: Readonly<Record<string, unknown>>) => updateRow("projects", PROJECT, columns)
const setTask = (id: TaskId, columns: Readonly<Record<string, unknown>>) => updateRow("tasks", id, columns)
const task = (id: TaskId = TASK) => Effect.flatMap(TaskRepo, (r) => r.get(id)).pipe(Effect.map((t) => t ?? assert.fail(`task ${id} is gone`)))
const reviewOf = Effect.map(task(), (t) => t.review)
const startRev = (manual = false) => Effect.flatMap(Reviews, (r) => r.start(TASK, manual))
const startSum = (manual = false) => Effect.flatMap(Summaries, (s) => s.start(TASK, manual))

const settle = Effect.gen(function* () {
  const [sql, runs, reactor, checkpoints] = [yield* SqlClient.SqlClient, yield* Runs, yield* Reactor, yield* Checkpoints]
  for (let i = 0; i < 4; i++) {
    yield* reactor.idle
    for (const { id } of yield* sql<{ readonly id: TaskId }>`SELECT id FROM tasks`.pipe(Effect.orDie)) {
      yield* runs.launched(id)
      yield* checkpoints.settled(id)
    }
    yield* reactor.idle
  }
})

const asked = (thread: TaskId) =>
  Effect.flatMap(ThreadReaders, (rs) =>
    Effect.flatMap(rs.firstUserMessage(thread), (n) => (n === null ? Effect.succeed("") : Effect.map(rs.userMessage(thread, n), (m) => m?.text ?? ""))),
  )
const notices = (id: TaskId) =>
  Effect.flatMap(Threads, (t) => t.stored(id)).pipe(
    Effect.orDie,
    Effect.map((s) => s.entries.map((e): Item => e.item).flatMap((i) => (i.type === "notice" ? [i.text] : []))),
  )
const threadsOf = (type: string | null) =>
  Effect.flatMap(TaskRepo, (r) => r.reviewThreads(TASK)).pipe(Effect.map((ts) => ts.filter((t) => t.task_type === type)))
const expectRefusal = <A, E, R>(eff: Effect.Effect<A, E, R>, want: string) =>
  Effect.map(Effect.exit(eff), (e) => is(Exit.isFailure(e) ? failureText(e.cause) : "", want))

const REVIEW_DONE: Review = {
  thread_id: TaskId.make("old"),
  state: "passed",
  head: "abc",
  summary: "Fine.",
  issues: [],
  fixes: 0,
  extra_rounds: 0,
  updated_at: AT,
  reviewers: [],
}
const reviewing = (n: number, over: Partial<Review> = {}) =>
  Effect.gen(function* () {
    const repo = yield* ReviewRepo
    const ids = Array.from({ length: n }, (_, i) => TaskId.make(`rv${i}`))
    for (let i = 0; i < n; i++) {
      const id = ids[i] ?? assert.fail()
      const cols = {
        profile_id: ProfileId.make("p"),
        project_id: PROJECT,
        parent_id: TASK,
        task_type: null,
        title: `Review ${i}`,
        description: "",
        model: null,
        effort: null,
        claude_config_id: null,
      }
      yield* repo.insertThread(id, cols, AT)
    }
    const reviewers = ids.map((id, i) => ({ thread_id: id, label: `r${i}`, state: "running" as const, summary: null, issues: [], after_run: RunId.make("") }))
    yield* setTask(TASK, {
      review: patch(REVIEW_DONE, { thread_id: ids[0] ?? TASK, state: "running", summary: null, started_at: AT, reviewers, ...over }),
      status: "in_progress",
    })
    return ids
  })

const reviewer = (thread: TaskId) => fakeAgent({ task: thread, kind: "review" })
const output = (agent: FakeAgent, lines: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const [handler, fs] = [yield* RunOutput, yield* FileSystem.FileSystem]
    for (const line of lines) {
      yield* agent.write([line])
      yield* handler.handle(
        yield* agent.row,
        yield* Schema.encodeEffect(Json)(line).pipe(Effect.orDie),
        Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size),
      )
    }
  })
const RESULT = { type: "result", subtype: "success", is_error: false, total_cost_usd: 0, num_turns: 1, session_id: "s1" }
const said = (text: string) => ({ type: "assistant", message: { id: "m1", role: "assistant", content: [{ type: "text", text }] }, session_id: "s1" })
const ends = (agent: FakeAgent, ok = true, all = true) =>
  (ok ? output(agent, [RESULT]) : Effect.void).pipe(
    Effect.andThen(
      Effect.flatMap(RunEnds, (e) =>
        e.ended({ _tag: "RunExited", run: agent.run.id, task: agent.run.task_id, exit: { code: ok ? 0 : 1, signal: null }, errorTail: "" }),
      ),
    ),
    Effect.andThen(all ? settle : Effect.flatMap(Reactor, (r) => r.idle)),
  )
const submit = (thread: TaskId, agent: FakeAgent, args: Parameters<Reviews["Service"]["submit"]>[2]) =>
  Effect.flatMap(task(thread), (t) => Effect.flatMap(Reviews, (r) => r.submit(t, agent.run.id, args)))
const pass = (thread: TaskId, agent: FakeAgent, summary = "") => submit(thread, agent, { verdict: "pass", summary, serious_issues: [] })

describe("starting a review", () => {
  test("each reviewer reviews in a thread of its own, with its own instructions and skills, kept to the next review", function* () {
    yield* reviewable()
    const security = R({ model: "opus", prompt: " Only look for security holes. ", skills: ["audit"] })
    yield* setProject({ review_prompt: "Check the project's rules.", reviewers: [security, R({ model: "haiku" })] })
    const started = yield* startRev(true)
    const r = yield* reviewOf
    eq([started?.status, r?.reviewers.map((p) => `${p.label}:${p.state}`)], ["in_progress", ["Claude · opus:running", "Claude · haiku:running"]])
    const [a = assert.fail("no a"), b = assert.fail("no b")] = r?.reviewers.map((p) => p.thread_id) ?? []
    const [first, second] = [yield* asked(a), yield* asked(b)]
    assert.isTrue(first.includes("Only look for security holes.") && !first.includes("Check the project's rules."), first)
    assert.isTrue(
      first.includes("Use this skill while you review: `/audit` (invoke each with the `Skill` tool).") && !second.includes("while you review"),
      first,
    )
    assert.isTrue(second.includes("Check the project's rules.") && !second.includes("security holes"), second)
    assert.isTrue(first.startsWith('Review the work on task X-1: "Fix it".'), first)
    const repo = yield* ReviewRepo
    eq([yield* repo.skills(a), yield* repo.skills(b)], [["audit"], []])
    eq((yield* threadsOf(null)).map((t) => `${t.title}|${t.kind}|${t.parent_id}|${t.model}`).toSorted(), [
      `Review of X-1 (Claude · haiku)|review|${TASK}|haiku`,
      `Review of X-1 (Claude · opus)|review|${TASK}|opus`,
    ])
    yield* settle
    const [failed, ns] = [yield* reviewOf, yield* notices(TASK)]
    eq(
      [failed?.state, failed?.reviewers[0]?.state, (yield* task()).status, ns.filter((n) => n.startsWith("Reviewing the changes")).length],
      ["failed", "failed", "in_review", 1],
    )
    assert.include(ns, "Review didn't finish")
    yield* setProject({ reviewers: [R({ model: "opus" })] })
    yield* startRev(true)
    eq([(yield* reviewOf)?.reviewers.map((p) => p.thread_id), yield* repo.skills(a)], [[a], []])
    yield* settle
  })

  test("a review waits for the agent, and a commit reviewed isn't reviewed again by itself", function* () {
    const dir = yield* reviewable()
    const agent = yield* fakeAgent({ task: TASK })
    yield* setTask(TASK, { running: 1, status: "in_progress" })
    yield* expectRefusal(startRev(true), "Can't review: the agent is still working; its changes are reviewed when it finishes")
    assert.isNull(yield* startRev())
    yield* ends(agent, true, false)
    eq([(yield* task()).status, (yield* reviewOf)?.state], ["in_progress", "running"])
    yield* settle
    const head = yield* git(dir, ["rev-parse", "HEAD"])
    eq([(yield* reviewOf)?.head, (yield* reviewOf)?.state, (yield* task()).status], [head, "failed", "in_review"])
    is((yield* notices(TASK)).filter((n) => n.startsWith("Reviewing the changes")).length, 1)
    yield* setTask(TASK, { review: patch((yield* reviewOf) ?? REVIEW_DONE, { state: "passed" }) })
    assert.isNull(yield* startRev())
    assert.isNotNull(yield* startRev(true))
    yield* settle
  })

  test("a project that reviews by itself only; one with workflows has them review instead", function* () {
    yield* reviewable({ project: { auto_review: 0 } })
    assert.isNull(yield* startRev())
    yield* setProject({ auto_review: 1, use_workflows: 1 })
    eq([yield* startRev(), yield* reviewOf], [null, null])
    assert.isNotNull(yield* startRev(true))
    yield* settle
  })

  test("a branch without commits of its own is reviewed only when the agent changed code", function* () {
    const dir = yield* reviewable({ elsewhere: true })
    eq([yield* startRev(), yield* reviewOf], [null, null])
    assert.include(yield* notices(TASK), "Not reviewed: no code changes")
    yield* setTask(TASK, { pr_url: "https://github.com/o/deploy/pull/4" })
    assert.isNotNull(yield* startRev())
    const sent = yield* asked((yield* reviewOf)?.reviewers[0]?.thread_id ?? TASK)
    assert.isTrue(sent.includes("no commits of its own") && sent.includes("https://github.com/o/deploy/pull/4"), sent)
    yield* settle
    yield* setTask(TASK, { review: patch((yield* reviewOf) ?? REVIEW_DONE, { state: "issues" }) })
    assert.isNull(yield* startRev())
    yield* (yield* FileSystem.FileSystem).writeFileString(`${dir}/a.txt`, "x").pipe(Effect.orDie)
    assert.isNotNull(yield* startRev())
    yield* settle
  })

  it.effect("a task that started after its base branch is reviewed from where it started", () =>
    Effect.forEach(
      [true, false],
      (offMain) =>
        run(
          Effect.gen(function* () {
            const dir = yield* reviewable({ elsewhere: true })
            yield* git(dir, ["checkout", "-q", "main"])
            yield* git(dir, ["branch", "-q", "-D", "ia/x"])
            if (offMain) yield* git(dir, ["commit", "-q", "--allow-empty", "-m", "someone else's"])
            const from = yield* git(dir, ["rev-parse", offMain ? "HEAD" : "main"])
            yield* git(dir, ["checkout", "-q", "-b", "ia/x"])
            if (offMain) yield* git(dir, ["branch", "-q", "-f", "main", "HEAD~1"])
            yield* git(dir, ["update-ref", `refs/huntaway/start/${TASK}`, "HEAD"])
            yield* git(dir, ["commit", "-q", "--allow-empty", "-m", "its own"])
            yield* setTask(TASK, { base_branch: "main", start_from: { type: "commit", commit: from }, pr_url: "https://github.com/o/r/pull/3" })
            yield* startRev(true)
            const [thread] = yield* threadsOf(null)
            const sent = yield* asked(thread?.id ?? TASK)
            const own = `\`git diff ${from}...HEAD\`) rather than \`pr_diff\``
            if (offMain) assert.isTrue(sent.includes(own) && sent.includes("only for its description and comments"), sent)
            else assert.isTrue(!sent.includes("rather than `pr_diff`") && sent.includes("review the pull request's changes"), sent)
            yield* settle
          }),
        ),
      { concurrency: 1 },
    ),
  )

  test("Review now from Needs attention moves the task to In progress and starts a fresh cycle of fixes", function* () {
    yield* reviewable({ status: "needs_attention" })
    yield* setTask(TASK, { attention_reason: "found", review: patch(REVIEW_DONE, { state: "issues", issues: ["x"], fixes: 2, extra_rounds: 1 }) })
    const t = yield* startRev(true)
    eq([t?.status, t?.attention_reason, t?.review?.fixes, t?.review?.extra_rounds], ["in_progress", null, 0, 0])
    assert.include(
      yield* asked(t?.review?.thread_id ?? TASK),
      "The previous review found these serious issues, and the agent was asked to fix them. Check that they're fixed:\n\n- x",
    )
    yield* settle
  })
})

describe("a review's outcome", () => {
  test("the review waits for every reviewer and combines their issues; out of rounds, it's left for the user", function* () {
    yield* reviewable({ project: { review_rounds: 0 } })
    const [a = assert.fail(), b = assert.fail(), c = assert.fail()] = yield* reviewing(3)
    const ra = yield* reviewer(a)
    yield* pass(a, ra, "Looks good.")
    yield* ends(ra)
    eq([(yield* reviewOf)?.state, (yield* reviewOf)?.reviewers[0]?.state], ["running", "passed"])
    const rb = yield* reviewer(b)
    yield* submit(b, rb, { verdict: "needs_fixes", summary: "One bug.", serious_issues: ["the bug"] })
    yield* ends(rb)
    yield* ends(yield* reviewer(c), false)
    const [r, t] = [yield* reviewOf, yield* task()]
    eq([r?.state, r?.issues, r?.reviewers.map((p) => p.state)], ["issues", ["(r1) the bug"], ["passed", "issues", "failed"]])
    eq([t.status, t.attention_reason], ["needs_attention", "The 3 reviewers found 1 serious issue"])
    assert.include(yield* notices(TASK), "The 3 reviewers found 1 serious issue")
    yield* expectRefusal(pass(a, ra), "no review is in progress, so there's nothing to submit")
  })

  test("serious issues go back to the agent while the task waits in In progress with rounds left", function* () {
    yield* reviewable()
    const [a = assert.fail()] = yield* reviewing(1)
    const ra = yield* reviewer(a)
    yield* submit(a, ra, { verdict: "needs_fixes", summary: "A bug.", serious_issues: ["the bug"] })
    yield* ends(ra, true, false)
    const [r, sent] = [yield* reviewOf, yield* (yield* ThreadReaders).lastUserMessage(TASK)]
    eq([r?.state, r?.fixes, sent?.review_round, sent?.auto, (yield* task()).status], ["issues", 1, 1, true, "in_progress"])
    assert.isTrue(sent?.text.startsWith("The review found 1 serious issue in your changes:\n\n1. the bug\n\n") ?? false, sent?.text)
    yield* settle
  })

  test("a passed review starts the summaries", function* () {
    yield* reviewable()
    const [a = assert.fail()] = yield* reviewing(1)
    const ra = yield* reviewer(a)
    yield* pass(a, ra, "Fine.")
    yield* ends(ra, true, false)
    const t = yield* task()
    eq([t.status, t.review?.state, t.summaries.map((s) => s.state)], ["in_review", "passed", ["running"]])
    assert.include(yield* notices(TASK), "Review passed")
    yield* settle
  })

  test("each submission is kept for statistics, with the effort the work was done at", function* () {
    yield* reviewable()
    const sql = yield* SqlClient.SqlClient
    const round = "2026-10-01T10:00:00.000Z"
    const [a = assert.fail(), b = assert.fail(), c = assert.fail()] = yield* reviewing(3, { started_at: Timestamp.make(round) })
    const work = (at: string, effort: string | null) =>
      Effect.flatMap(fakeAgent({ task: TASK }), (agent) =>
        sql`UPDATE runs SET created_at = ${at}, effort = ${effort}, status = 'exited' WHERE id = ${agent.run.id}`.pipe(Effect.orDie),
      )
    yield* sql`INSERT INTO settings (key, value) VALUES ('default_effort', 'medium')`.pipe(Effect.orDie)
    yield* work("1969-12-29T00:00:00.000Z", null)
    const ra = yield* reviewer(a)
    yield* pass(a, ra, "Fine at first.")
    yield* submit(a, ra, { verdict: "needs_fixes", summary: "One bug, and a nit.", serious_issues: ["the bug"], minor_issues: ["a nit", "another"] })
    yield* work("1969-12-30T00:00:00.000Z", "low")
    yield* setTask(TASK, { effort: "xhigh" })
    yield* sql`UPDATE settings SET value = 'max' WHERE key = 'default_effort'`.pipe(Effect.orDie)
    yield* pass(b, yield* reviewer(b), "Fine.")
    yield* work("1969-12-31T00:00:00.000Z", "")
    yield* pass(c, yield* reviewer(c), "Fine.")
    type StatRow = {
      readonly thread_id: string
      readonly round: string
      readonly run_id: string
      readonly verdict: string
      readonly serious: number
      readonly minor: number
      readonly minor_noted: number
      readonly label: string
      readonly effort: string | null
    }
    const rows = yield* sql<StatRow>`SELECT thread_id, round, run_id, verdict, serious, minor, minor_noted, label, effort FROM review_stats ORDER BY id`.pipe(
      Effect.orDie,
    )
    const fmt = rows.map(
      (r) => `${r.thread_id}|${r.round}|${r.run_id === ra.run.id}|${r.verdict}|${r.serious}|${r.minor}|${r.minor_noted}|${r.label}|${r.effort}`,
    )
    eq(fmt, [`${a}|${round}|true|issues|1|2|1|r0|medium`, `${b}|${round}|false|pass|0|0|0|r1|low`, `${c}|${round}|false|pass|0|0|0|r2|null`])
  })

  test("a verdict from an earlier round doesn't count", function* () {
    yield* reviewable()
    const [thread = assert.fail()] = yield* reviewing(1)
    const a = yield* reviewer(thread)
    yield* ends(a)
    eq([(yield* reviewOf)?.state, (yield* reviewOf)?.reviewers[0]?.summary], ["failed", "The reviewer finished without submitting a verdict."])
    const r = (yield* reviewOf) ?? REVIEW_DONE
    yield* setTask(TASK, { review: patch(r, { state: "running", reviewers: r.reviewers.map((p) => patch(p, { state: "running", after_run: a.run.id })) }) })
    const b = yield* reviewer(thread)
    yield* submit(thread, b, { verdict: "needs_fixes", summary: "A bug.", serious_issues: ["the bug"] })
    yield* expectRefusal(pass(thread, a), "the review this run was asked for has ended, so there's nothing to submit")
    yield* ends(b)
    eq([(yield* reviewOf)?.state, (yield* reviewOf)?.issues], ["issues", ["the bug"]])
  })

  test("submit_review is only for a review thread with a part in progress", function* () {
    yield* reviewable()
    const agent = yield* fakeAgent({ task: TASK })
    yield* expectRefusal(
      (yield* Reviews).submit(yield* task(), agent.run.id, { verdict: "pass", serious_issues: [] }),
      "submit_review is only for review threads",
    )
    const [thread = assert.fail()] = yield* reviewing(1, { state: "passed" })
    yield* expectRefusal(pass(thread, yield* reviewer(thread)), "no review is in progress, so there's nothing to submit")
  })
})

describe("stopping a review", () => {
  test("the agent working again stops every reviewer; the stopped runs ending don't change it", function* () {
    yield* reviewable()
    const [a = assert.fail(), b = assert.fail()] = yield* reviewing(2)
    const ra = yield* reviewer(a)
    yield* pass(a, ra)
    yield* ends(ra)
    const rb = yield* reviewer(b)
    yield* (yield* Runs).send(TASK, { text: "one more thing", source: "user" })
    yield* (yield* Reactor).idle
    const r = yield* reviewOf
    eq([r?.state, r?.summary], ["stopped", "Stopped because the agent started working on the task again."])
    eq([r?.reviewers.map((p) => p.state), (yield* rb.row).stop], [["passed", "stopped"], "requested"])
    yield* ends(rb, false)
    is((yield* reviewOf)?.state, "stopped")
  })

  test("the user's Stop stops the review and the summaries", function* () {
    yield* reviewable()
    yield* reviewing(2)
    const reviews = yield* Reviews
    eq(yield* reviews.stopTask(TASK), { stopped: true })
    const r = yield* reviewOf
    eq([r?.state, r?.summary, r?.reviewers.every((p) => p.state === "stopped")], ["stopped", "Stopped by the user.", true])
    assert.include(yield* notices(TASK), "Review stopped")
    yield* (yield* Reactor).idle
    eq([(yield* task()).status, (yield* reviewOf)?.state, yield* reviews.stopTask(TASK)], ["in_review", "stopped", { stopped: false }])
  })

  test("a reviewer whose run never started, or whose end the server missed, still ends its part after a restart", function* () {
    yield* reviewable()
    const [, b = assert.fail()] = yield* reviewing(2)
    const rb = yield* reviewer(b)
    yield* pass(b, rb, "Fine.")
    yield* output(rb, [RESULT])
    yield* (yield* SqlClient.SqlClient)`UPDATE runs SET status = 'exited' WHERE id = ${rb.run.id}`.pipe(Effect.orDie)
    yield* (yield* Reviews).reconcileAll
    const r = yield* reviewOf
    eq(
      r?.reviewers.map((p) => `${p.state}:${p.summary}`),
      ["failed:Couldn't start the review: the server stopped first", "passed:Fine."],
    )
    is(r?.state, "failed")
  })
})

const outOfRounds = (rounds: number, fixes: number) =>
  reviewable({ status: "needs_attention", project: { review_rounds: rounds } }).pipe(
    Effect.andThen(setTask(TASK, { attention_reason: "found", review: patch(REVIEW_DONE, { state: "issues", issues: ["the bug"], fixes }) })),
  )

describe("more rounds of fixes", () => {
  test("a task out of rounds of fixes can be given as many again", function* () {
    yield* outOfRounds(2, 2)
    const reviews = yield* Reviews
    const t = yield* reviews.extend(TASK)
    const sent = yield* (yield* ThreadReaders).lastUserMessage(TASK)
    eq([t.status, t.attention_reason, t.running, t.review?.fixes, t.review?.extra_rounds, sent?.review_round], ["in_progress", null, true, 3, 2, 3])
    assert.include(sent?.text ?? "", "1. the bug")
    assert.include(yield* notices(TASK), "Given 2 more rounds of fixes")
    yield* expectRefusal(reviews.extend(TASK), "the task hasn't used up its rounds of fixes")
    yield* settle
  })

  test(
    "rounds of fixes are given back if the agent can't start",
    function* () {
      yield* outOfRounds(0, 0)
      assert.isTrue(Exit.isFailure(yield* Effect.exit((yield* Reviews).extend(TASK))))
      const t = yield* task()
      eq([t.review?.fixes, t.review?.extra_rounds, t.status], [0, 0, "needs_attention"])
    },
    { noAgents: true },
  )
})

const passed = (project: Readonly<Record<string, unknown>> = {}) => reviewable({ project }).pipe(Effect.tap(() => setTask(TASK, { review: REVIEW_DONE })))
const beingWritten = (id: TaskId): ChangeSummary => ({ thread_id: id, label: "Claude", state: "running", head: "abc", text: null, updated_at: AT })

describe("summaries", () => {
  const summaries = Effect.map(task(), (t) => t.summaries)

  test("a passed review is summarised by the project's summarizer, in a thread of its own", function* () {
    yield* passed({ summarizers: [R({ model: "haiku" })] })
    assert.isNotNull(yield* startSum())
    const [sum] = yield* summaries
    eq([sum?.state, sum?.label], ["running", "Claude · haiku"])
    eq(
      (yield* threadsOf("summary")).map((t) => `${t.id}|${t.model}|${t.parent_id}|${t.title}`),
      [`${sum?.thread_id}|haiku|${TASK}|Summary of X-1`],
    )
    const text = yield* asked(sum?.thread_id ?? TASK)
    assert.isTrue(text.startsWith('Summarise the changes made for task X-1: "Fix it".') && text.includes("> Fine."), text)
    yield* settle
    eq([(yield* task()).status, (yield* summaries)[0]?.state], ["in_review", "failed"])
    assert.isNotNull(yield* startSum(true))
    is((yield* threadsOf("summary")).length, 1)
    yield* settle
  })

  test("a summary is what its summarizer wrote since it was asked; a commit summarised isn't again by itself", function* () {
    const dir = yield* passed()
    yield* startSum()
    yield* settle
    const [thread = assert.fail()] = yield* threadsOf("summary")
    const head = yield* git(dir, ["rev-parse", "HEAD"])
    const writing = (after_run: RunId) => patch(beingWritten(thread.id), { head, after_run })
    yield* setTask(TASK, { summaries: [writing((yield* (yield* ReviewRepo).latestRun(thread.id)) ?? RunId.make(""))] })
    const agent = yield* reviewer(thread.id)
    yield* output(agent, [said("  ## What changed\n\nA fix.  ")])
    yield* ends(agent)
    const [done] = yield* summaries
    eq([done?.state, done?.text, yield* startSum()], ["done", "## What changed\n\nA fix.", null])
    assert.include(yield* notices(TASK), "Changes summarised")
    yield* setTask(TASK, { summaries: [writing(agent.run.id)] })
    yield* (yield* Threads).userMessage(thread.id, "again", { auto: true }).pipe(Effect.orDie)
    yield* ends(yield* reviewer(thread.id))
    is((yield* summaries)[0]?.state, "failed")
  })

  test("only a passed review in a project that summarises is summarised by itself", function* () {
    yield* passed({ auto_summary: 0 })
    assert.isNull(yield* startSum())
    yield* setProject({ auto_summary: 1 })
    yield* setTask(TASK, { review: patch(REVIEW_DONE, { state: "issues" }) })
    assert.isNull(yield* startSum())
    yield* setTask(TASK, { review: REVIEW_DONE, status: "ready_for_merge" })
    assert.isNull(yield* startSum())
    yield* setTask(TASK, { status: "in_review" })
    yield* setProject({ use_workflows: 1 })
    eq([yield* startSum(), (yield* summaries).length, (yield* threadsOf("summary")).length], [null, 0, 0])
  })

  test("a project without summarizers uses its profile's, and its own over them", function* () {
    yield* passed()
    yield* (yield* SqlClient.SqlClient)`UPDATE profiles SET summarizers = ${yield* toJson([R({ model: "haiku" })])} WHERE id = 'p'`.pipe(Effect.orDie)
    yield* startSum()
    is((yield* summaries)[0]?.label, "Claude · haiku")
    yield* settle
    yield* setProject({ summarizers: [R({ model: "sonnet" })] })
    yield* startSum(true)
    eq([(yield* summaries)[0]?.label, (yield* threadsOf("summary")).length], ["Claude · sonnet", 2])
    yield* settle
  })

  test("each summarizer writes in a thread of its own; one added later is written without redoing the others; out or reordered, the summaries follow", function* () {
    const dir = yield* passed()
    const [plain, skilled] = [R({ name: "Plain" }), R({ name: "Skilled", skills: ["tldr"], prompt: "Be brief." })]
    yield* setProject({ summarizers: [plain, skilled] })
    yield* startSum()
    const all = yield* summaries
    eq(
      all.map((x) => `${x.name ?? null}|${x.state}|${(x.skills ?? []).join(",")}|${x.custom_prompt ?? false}`),
      ["Plain|running||false", "Skilled|running|tldr|true"],
    )
    const [p = assert.fail(), k = assert.fail()] = all.map((x) => x.thread_id)
    const [pt, kt] = [yield* asked(p), yield* asked(k)]
    is((yield* task(k)).title, "Summary of X-1 · Skilled")
    assert.isTrue(!pt.includes("/tldr") && kt.includes("`/tldr`") && kt.includes("Be brief."), kt)
    yield* settle
    const head = yield* git(dir, ["rev-parse", "HEAD"])
    const done = (id: TaskId, name: string) => patch(beingWritten(id), { name, state: "done", head, text: "Done." })
    yield* setTask(TASK, { summaries: [done(p, "Plain"), done(k, "Skilled")] })
    assert.isNull(yield* startSum())
    yield* setProject({ summarizers: [plain, skilled, R({ model: "haiku" })] })
    assert.isNotNull(yield* startSum())
    eq([(yield* summaries).map((x) => x.state), yield* asked(p)], [["done", "done", "running"], pt])
    yield* settle
    yield* setTask(TASK, { summaries: [done(p, "Plain"), done(k, "Skilled")] })
    yield* setProject({ summarizers: [skilled, plain] })
    eq([yield* startSum(), (yield* summaries).map((x) => x.name)], [null, ["Skilled", "Plain"]])
    yield* setProject({ summarizers: [plain] })
    eq([yield* startSum(), (yield* summaries).map((x) => x.name)], [null, ["Plain"]])
  })

  test("the agent working again, or the user's Stop, stops the summaries being written", function* () {
    yield* passed()
    const [t1, t2] = [TaskId.make("s1"), TaskId.make("s2")]
    yield* setTask(TASK, { summaries: [patch(beingWritten(t1), { state: "done" }), beingWritten(t2)] })
    eq(yield* (yield* Reviews).stopTask(TASK), { stopped: true })
    eq(
      (yield* summaries).map((x) => `${x.state}:${x.text}`),
      ["done:null", "stopped:Stopped by the user."],
    )
    yield* setTask(TASK, { summaries: [beingWritten(t2)] })
    yield* (yield* Runs).send(TASK, { text: "one more thing", source: "user" })
    yield* (yield* Reactor).idle
    eq(
      (yield* summaries).map((x) => `${x.state}:${x.text}`),
      ["stopped:Stopped because the agent started working on the task again."],
    )
    yield* settle
  })

  test("a review doesn't take a summary thread for a reviewer's", function* () {
    yield* passed()
    yield* startSum()
    yield* settle
    const [thread] = yield* threadsOf("summary")
    yield* startRev(true)
    assert.notStrictEqual((yield* reviewOf)?.reviewers[0]?.thread_id, thread?.id)
    yield* settle
  })
})

describe("reviewers and summarizers on any agent", () => {
  test(
    "a reviewer or summarizer on Codex or an ACP agent reviews and summarises in a thread launched on it",
    function* () {
      yield* reviewable()
      const configs = yield* AgentConfigs
      const [codex, acp] = [
        yield* configs.create({ name: "codex", agent: "codex" }).pipe(Effect.orDie),
        yield* configs.create({ name: "gemini", agent: "acp" }).pipe(Effect.orDie),
      ]
      yield* setProject({
        reviewers: [R({ claude_config_id: codex.id, model: "gpt-6.1-sol", effort: "high" }), R({ claude_config_id: acp.id, model: "gem-3" })],
        summarizers: [R({ claude_config_id: codex.id, model: "gpt-6.1-sol", effort: "low" })],
      })
      yield* startRev(true)
      const threads = (yield* threadsOf(null)).toSorted((x, y) => x.title.localeCompare(y.title))
      eq(
        threads.map((t) => `${t.claude_config_id}|${t.model}|${t.effort}`),
        [`${codex.id}|gpt-6.1-sol|high`, `${acp.id}|gem-3|null`],
      )
      const facts = yield* LaunchFacts
      for (const [thread, runtime] of [
        [threads[0], "codex"],
        [threads[1], "acp"],
      ] as const) {
        const th = thread ?? assert.fail("no thread")
        const prepared = yield* facts.launch((yield* reviewer(th.id)).run, "Review it").pipe(Effect.orDie)
        eq([prepared.runStart?.runtime, prepared.runStart?.model], [runtime, th.model])
      }
      yield* settle
      yield* setTask(TASK, { status: "in_review" })
      yield* startSum(true)
      const [summary = assert.fail("no summary")] = yield* threadsOf("summary")
      const prepared = yield* facts.launch((yield* reviewer(summary.id)).run, "Summarise it").pipe(Effect.orDie)
      eq(
        [summary.claude_config_id, summary.model, summary.effort, prepared.runStart?.runtime, prepared.runStart?.effort],
        [codex.id, "gpt-6.1-sol", "low", "codex", "low"],
      )
      yield* settle
    },
    { exe: "/opt/huntaway/bin/huntaway" },
  )

  test("stopTask stops a running reviewer and a running summary together", function* () {
    yield* reviewable()
    yield* reviewing(1)
    yield* setTask(TASK, { summaries: [beingWritten(TaskId.make("s1"))] })
    const stopped = yield* (yield* Reviews).stopTask(TASK)
    eq([stopped.stopped, (yield* reviewOf)?.state, (yield* task()).summaries?.[0]?.state], [true, "stopped", "stopped"])
    yield* settle
  })
})
