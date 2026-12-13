import { assert, describe, it } from "@effect/vitest"
import { Duration, Result } from "effect"
import { approvedByReviews } from "../PullRequests.ts"
import { backoff, storedPr } from "../PrWatch.ts"
import { LOG_CHARS, LOG_LINE_CHARS, LOG_LINES, logTail } from "./failed.ts"
import { wakeEvents } from "./inReview.ts"
import { statesOf, statesQuery } from "./merged.ts"
import { BODY_MAX, compare, EVENTS, note, parsePr, QUERY, SEEN_MAX, seenNothing, summary, THREADS, trimmed } from "./pr.ts"
import type { Compared, Pr, Seen } from "./pr.ts"
import { parseTarget, targetLabel, targetOf } from "./target.ts"
import type { Target } from "./target.ts"

type Check = readonly [string, string, string, boolean]
type Comment = readonly [string, string, string]

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const checkRun = (name: string, over: Record<string, unknown>) => ({ __typename: "CheckRun", name, isRequired: false, ...over })
const checkNodes = (head: string, checks: ReadonlyArray<Check>) =>
  checks.map(([n, status, c, isRequired], i) =>
    checkRun(n, { databaseId: `${head}${i}`, status, conclusion: c || null, detailsUrl: `https://github.com/o/r/actions/runs/${i}`, isRequired }),
  )
const commentNodes = (comments: ReadonlyArray<Comment>) =>
  comments.map(([id, login, body]) => ({ id, author: { login }, body, url: `https://github.com/o/r/pull/7#${id}`, createdAt: `2026-10-31T00:00:${id}Z` }))
const rollup = (nodes: ReadonlyArray<unknown>) => ({ nodes: [{ commit: { statusCheckRollup: { contexts: { nodes } } } }] })
const PR_BASE = {
  url: "https://github.com/o/r/pull/7",
  number: 7,
  title: "A change",
  state: "OPEN",
  isDraft: false,
  baseRefName: "main",
  mergeable: "MERGEABLE",
  mergeStateStatus: "CLEAN",
  reviewDecision: null,
  reviews: { nodes: [] },
  reviewThreads: { nodes: [] },
}
const response = (
  viewer: string,
  head: string,
  checks: ReadonlyArray<Check>,
  comments: ReadonlyArray<Comment>,
  over: Readonly<Record<string, unknown>> = {},
) => ({
  data: {
    viewer: { login: viewer },
    repository: {
      pullRequest: { ...PR_BASE, headRefOid: head, commits: rollup(checkNodes(head, checks)), comments: { nodes: commentNodes(comments) }, ...over },
    },
  },
})
const pr = (v: unknown): Pr => {
  const p = parsePr(v)
  return Result.isSuccess(p) ? p.success : assert.fail(p.failure)
}
const r = (checks: ReadonlyArray<Check>, comments: ReadonlyArray<Comment> = [], over: Readonly<Record<string, unknown>> = {}, viewer = "me", head = "a1") =>
  pr(response(viewer, head, checks, comments, over))
const all = [...EVENTS]
const evs = (c: Compared["news"]): ReadonlyArray<string> => c?.news.events ?? []
const seen = (o: Partial<Seen>): Seen => ({ ...seenNothing, ...o })
const tgt = (host: string, owner: string, name: string, number: number): Target => ({ host, owner, name, number })
const parsed = (given: string, def: readonly [string, string] | null) => {
  const t = parseTarget(given, def)
  return Result.isSuccess(t) ? t.success : assert.fail(t.failure)
}
const wm = (mergeable: string, checks: ReadonlyArray<Check> = []) => r(checks, [], { mergeable })
const wc = (nodes: ReadonlyArray<unknown>) => r([], [], { commits: rollup(nodes) })
const tj = (name: string, status: string, conclusion: string | null, suite: string) =>
  checkRun(name, {
    databaseId: name.length,
    status,
    conclusion,
    detailsUrl: null,
    checkSuite: { databaseId: 5, status: suite, workflowRun: { workflow: { name: "Tests" } } },
  })
const passedJob = (databaseId: number, name: string) =>
  checkRun(name, {
    databaseId,
    status: "COMPLETED",
    conclusion: "SUCCESS",
    detailsUrl: `https://github.com/dire-kiwi/huntaway/actions/runs/40975665970/job/${databaseId}`,
    checkSuite: { workflowRun: { workflow: { name: "Tests" } } },
  })
const review = (login: string, state: string, authorAssociation = "MEMBER") => ({ author: { login }, state, authorAssociation })
const threads = (first: number, n: number) =>
  Array.from({ length: n }, (_, k) => {
    const i = first + k
    const createdAt = `2026-10-31T01:${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}Z`
    return {
      path: "a.rs",
      comments: { nodes: [{ id: `T${i}`, author: { login: "carol" }, body: "x", url: "u", createdAt, path: "a.rs", line: i, originalLine: null }] },
    }
  })

describe("pull requests' targets", () => {
  it("takes a number, a repository and number, or a URL", () => {
    const repo = ["github.com", "o/r"] as const
    const [t12, t3, t9, t5] = [
      tgt("github.com", "o", "r", 12),
      tgt("github.com", "other", "thing", 3),
      tgt("github.com", "a", "b", 9),
      tgt("acme.ghe.com", "o", "r", 5),
    ]
    for (const [g, d, w] of [
      ["12", repo, t12],
      [" #12 ", repo, t12],
      ["12.0", repo, t12],
      ["other/thing#3.00", repo, t3],
      ["other/thing#3", repo, t3],
      ["https://github.com/a/b/pull/9/files#diff-1", null, t9],
      ["https://www.github.com/a/b/pull/9", null, t9],
      ["5", ["acme.ghe.com", "o/r"] as const, t5],
    ] as const)
      eq(parsed(g, d), w)
    assert.strictEqual(targetLabel(parsed("https://ACME.ghe.com/o/r/pull/5", null)), "acme.ghe.com/o/r#5")
    const none = parseTarget("12", null)
    assert.isTrue(Result.isFailure(none) && none.failure.includes("give its URL"))
    for (const bad of " 0 0.0 12.5 12. 1e3 abc https://github.com/a/b/issues/9 https://github.com/a/b/pull/x a/b/c#1 o/r#".split(" "))
      assert.isTrue(Result.isFailure(parseTarget(bad, repo)), bad)
    const w = storedPr({ target: t5, events: all }, null)
    eq([w.url, w.repo, targetOf(w)], ["https://acme.ghe.com/o/r/pull/5", "acme.ghe.com/o/r", t5])
  })
})

describe("what's news to the agent", () => {
  it("reports checks, comments/reviews, conflicts (HA-287), merged/closed, bounded seen, ghosts, and trims", () => {
    const [fail, pass]: readonly [Check, Check] = [
      ["test", "COMPLETED", "FAILURE", false],
      ["lint", "COMPLETED", "SUCCESS", false],
    ]
    const p = r([fail, pass], [["01", "alice", "old"]], {}, "bot")
    const c = compare(null, p, all)
    const told0 = c.news?.told ?? assert.fail("no news")
    eq([evs(c.news), c.quiet.remarks, c.news?.news.checks?.failed[0]?.name, c.news?.news.checks?.outcome], [["checks_failed"], ["01"], "test", "failed"])
    eq([told0.head, told0.failed.length, compare(told0, p, all).news], ["a1", 1, null])
    assert.isNull(compare(null, r([["test", "IN_PROGRESS", "", false]], [], {}, "bot"), all).news)

    const [req, slow]: readonly [Check, Check] = [
      ["req", "COMPLETED", "SUCCESS", true],
      ["slow", "IN_PROGRESS", "", false],
    ]
    const checks = (head: string) => r([req, slow], [], {}, "bot", head)
    const c2 = compare(seenNothing, checks("a1"), all)
    const t2 = c2.news?.told ?? assert.fail("no news")
    eq([evs(c2.news), note(c2.news?.news)], [["checks_passed"], "Pull request #7: all required checks passed (1 other still running) (see pull_request)."])
    eq([compare(t2, checks("a1"), all).news, evs(compare(t2, checks("b2"), all).news)], [null, ["checks_passed"]])
    const [ca, cb]: readonly [Check, Check] = [
      ["a", "COMPLETED", "SUCCESS", false],
      ["b", "QUEUED", "", false],
    ]
    assert.isNull(compare(seenNothing, r([ca, cb], [], {}, "bot"), all).news)
    const told2 = seen({ head: "a1", failed: ["run:a10"] })
    const xFail: Check = ["x", "COMPLETED", "FAILURE", false]
    assert.isNull(compare(told2, r([xFail], [], {}, "bot"), all).news)
    eq(evs(compare(told2, wc([{ ...checkNodes("a1", [xFail])[0], databaseId: 99 }]), all).news), ["checks_failed"])

    const s0 = seen({ remarks: ["01"] })
    const reviews = [
      { id: "R1", author: { login: "carol" }, state: "CHANGES_REQUESTED", body: "", url: "u", submittedAt: "2026-10-31T00:01:00Z" },
      { id: "R2", author: { login: "carol" }, state: "COMMENTED", body: "", url: "u", submittedAt: "2026-10-31T00:01:00Z" },
      { id: "R3", author: { login: "me" }, state: "PENDING", body: "draft", url: "u", submittedAt: null },
    ]
    const tNode = {
      id: "T1",
      author: { login: "carol" },
      body: "Off by one",
      url: "u",
      createdAt: "2026-10-31T00:00:59Z",
      path: "src/a.rs",
      line: null,
      originalLine: 12,
    }
    const comms: ReadonlyArray<Comment> = [
      ["01", "alice", "old"],
      ["02", "me", "my reply"],
      ["03", "bob", "<!-- bot -->Please fix"],
    ]
    const cm = compare(s0, r([], comms, { reviews: { nodes: reviews }, reviewThreads: { nodes: [{ path: "src/a.rs", comments: { nodes: [tNode] } }] } }), all)
    const cs = cm.news?.news.comments ?? []
    eq([evs(cm.news), cm.quiet.remarks, cm.news?.told.remarks], [["comments"], ["01", "02", "R2"], ["01", "02", "R2", "03", "T1", "R1"]])
    eq(
      cs.map((x) => `${x.author}:${x.kind}`),
      ["bob:comment", "carol:review_comment", "carol:review"],
    )
    eq([cs[0]?.body, cs[1]?.path, cs[1]?.line, cs[2]?.review_state], ["Please fix", "src/a.rs", 12, "changes_requested"])
    assert.strictEqual(note(cm.news?.news), "Pull request #7: 3 new comments or reviews from bob, carol (see pull_request).")
    const none = compare(s0, r([], [["03", "bob", "x"]]), ["conflicts"])
    assert.isTrue(none.news === null && !none.quiet.remarks.includes("03"))

    const cf = compare(null, wm("CONFLICTING"), all)
    const told = cf.news?.told ?? assert.fail("no news")
    eq(
      [evs(cf.news), told.conflicting, compare(told, wm("CONFLICTING"), all).news, compare(told, wm("UNKNOWN"), all).quiet.conflicting],
      [["conflicts"], true, null, true],
    )
    const { quiet } = compare(told, wm("MERGEABLE"), all)
    eq([quiet.conflicting, evs(compare(quiet, wm("CONFLICTING"), all).news)], [false, ["conflicts"]])

    const chkEv = ["checks_failed", "checks_passed"]
    const w = compare(seenNothing, wm("CONFLICTING"), chkEv, true)
    const wtold = w.news?.told ?? assert.fail("no news")
    eq(
      [evs(w.news), note(w.news?.news), wtold.conflicting, w.quiet.conflicting],
      [["conflicts"], "Pull request #7: it conflicts with main (see pull_request).", false, false],
    )
    eq([evs(compare(wtold, wm("CONFLICTING"), chkEv, true).news), evs(compare(wtold, wm("CONFLICTING"), all, true).news)], [["conflicts"], ["conflicts"]])
    const wanted = compare(seenNothing, wm("CONFLICTING"), all, true).news?.told ?? assert.fail("no news")
    eq([wanted.conflicting, evs(compare(wanted, wm("CONFLICTING"), all, true).news)], [true, ["conflicts"]])
    const prog: ReadonlyArray<Check> = [["test", "IN_PROGRESS", "", false]]
    for (const [m, ch, ev] of [
      ["CONFLICTING", prog, chkEv],
      ["UNKNOWN", [], chkEv],
      ["MERGEABLE", [], chkEv],
      ["CONFLICTING", [], ["comments"]],
    ] as const)
      assert.isNull(compare(seenNothing, wm(m, ch), ev, true).news)
    eq(evs(compare(seenNothing, wm("CONFLICTING", [["test", "COMPLETED", "FAILURE", false]]), chkEv, true).news), ["checks_failed"])
    assert.isNull(compare(wanted, wm("CONFLICTING"), wakeEvents("failures")).news)

    for (const [state, ev] of [
      ["MERGED", "merged"],
      ["CLOSED", "closed"],
    ] as const) {
      const mc = compare(seenNothing, r([], [], { state }), [])
      eq([evs(mc.news), note(mc.news?.news)], [[ev], `Pull request #7: it was ${ev} (see pull_request).`])
    }
    const p100 = r([], [], { reviewThreads: { nodes: threads(0, 100) } })
    const remarks = [...Array.from({ length: 100 }, (_, i) => `T${i}`), ...Array.from({ length: SEEN_MAX }, (_, i) => `old${i}`)]
    const c100 = compare(seen({ remarks }), p100, all)
    eq([c100.news, c100.quiet.remarks.length], [null, SEEN_MAX])
    for (let i = 0; i < 100; i++) assert.isTrue(c100.quiet.remarks.includes(`T${i}`))
    assert.isTrue(!c100.quiet.remarks.includes("old99") && c100.quiet.remarks.includes("old100") && compare(c100.quiet, p100, all).news === null)

    const ghost = [{ ...commentNodes([["01", "ghost", "Hm"]])[0], author: null }]
    const n1 = note(compare(seenNothing, r([], [], { comments: { nodes: ghost } }), all).news?.news)
    const n2 = note(compare(seenNothing, r([], [], { comments: { nodes: [...commentNodes([["02", "bob", "x"]]), ...ghost] } }), all).news?.news)
    assert.strictEqual(n1, "Pull request #7: 1 new comment or review from someone (see pull_request).")
    assert.strictEqual(n2, "Pull request #7: 2 new comments or reviews from bob (see pull_request).")
    assert.strictEqual(trimmed("<!-- a -->Hi<!-- b --> there <!-- unclosed"), "Hi there")
    assert.strictEqual(trimmed("é".repeat(BODY_MAX + 5)), `${"é".repeat(BODY_MAX)}… [5 more characters]`)
  })
})

describe("GitHub's answers, logs, and approval", () => {
  it("reads responses, skipped jobs, errors, bots, GraphQL queries, logs, backoff, and approvals", () => {
    const statusCtx = {
      __typename: "StatusContext",
      context: "Vercel",
      state: "PENDING",
      targetUrl: "https://vercel.com/x",
      createdAt: "2026-10-30T20:00:00Z",
      isRequired: false,
    }
    const over = {
      url: "https://github.com/dire-kiwi/huntaway/pull/2",
      number: 2,
      title: "One prompt, several agents",
      state: "MERGED",
      baseRefName: "master",
      mergeable: "UNKNOWN",
      mergeStateStatus: "UNKNOWN",
      commits: rollup([passedJob(123802950792, "server"), passedJob(123802951119, "app"), statusCtx]),
    }
    const p = r([], [], over, "imeredith", "efcf49d5e5b97253016fb1fb7775829dd6e38f71")
    eq(
      p.checks.map((c) => `${c.name}|${c.state}|${c.key}|${c.job}`),
      [
        "Tests / server|Passed|run:123802950792|123802950792",
        "Tests / app|Passed|run:123802951119|123802951119",
        "Vercel|Pending|status:Vercel:2026-10-30T20:00:00Z|null",
      ],
    )
    const s = summary(p)
    eq([s.state, s.mergeable, s.checks.outcome, s.checks.pending, evs(compare(null, p, all).news)], ["merged", "unknown", "pending", ["Vercel"], ["merged"]])

    const skipped = wc([
      tj("tree", "COMPLETED", "SUCCESS", "COMPLETED"),
      tj("server", "COMPLETED", "SKIPPED", "COMPLETED"),
      tj("ui", "COMPLETED", "SKIPPED", "COMPLETED"),
    ])
    eq(
      skipped.checks.map((c) => `${c.name}|${c.state}|${c.conclusion}`),
      ["Tests / tree|Passed|success", "Tests / server|Passed|skipped", "Tests / ui|Passed|skipped"],
    )
    eq([summary(skipped).checks.outcome, evs(compare(seenNothing, skipped, all).news)], ["passed", ["checks_passed"]])

    const treeOk = tj("tree", "COMPLETED", "SUCCESS", "IN_PROGRESS")
    const early = wc([treeOk])
    eq(
      early.checks.map((c) => `${c.name}|${c.state}|${c.key}`),
      ["Tests / tree|Passed|run:4", "Tests / jobs still to start|Pending|suite:5"],
    )
    eq([summary(early).checks.outcome, evs(compare(seenNothing, early, all).news)], ["pending", []])
    eq(summary(wc([treeOk, tj("server", "IN_PROGRESS", null, "IN_PROGRESS")])).checks.pending, ["Tests / server"])
    assert.strictEqual(summary(wc([treeOk, tj("server", "COMPLETED", "FAILURE", "IN_PROGRESS")])).checks.outcome, "failed")

    const nf = {
      data: { viewer: { login: "me" }, repository: null },
      errors: [{ type: "NOT_FOUND", message: "Could not resolve to a Repository with the name 'o/r'." }],
    }
    eq(parsePr(nf), Result.fail("Could not resolve to a Repository with the name 'o/r'."))
    assert.isTrue(Result.isSuccess(parsePr({ ...response("me", "a1", [], []), errors: [{ message: "Resource not accessible by integration" }] })))

    const bots = [
      { id: "01", author: { __typename: "Bot", login: "renovate" }, body: "x", createdAt: "2026-10-31T00:01:00Z" },
      { id: "02", author: { __typename: "User", login: "bob" }, body: "y", createdAt: "2026-10-31T00:02:00Z" },
    ]
    eq(
      [r([], [], { comments: { nodes: bots } }).remarks.map((x) => x.bot), wakeEvents("failures"), wakeEvents("off")],
      [[true, false], ["checks_failed", "conflicts"], []],
    )
    for (const q of [QUERY, THREADS]) {
      assert.strictEqual(q.split("{").length, q.split("}").length, q)
      assert.isTrue(q.includes("reviewThreads(first: 100") && q.includes("pageInfo { hasNextPage endCursor }"), q)
    }
    assert.isTrue(!QUERY.includes("$after") && THREADS.includes("after: $after"))

    const q = statesQuery([tgt("github.com", "o", "r", 7), tgt("github.com", "o", "s", 8)])
    assert.isTrue(q.query.includes("pr0: repository(owner: $o0, name: $n0) { pullRequest(number: $p0) { state headRefOid"))
    assert.isTrue(
      q.query.includes("isRequired(pullRequestNumber: $p1)") && !q.query.includes("$number") && q.query.split("{").length === q.query.split("}").length,
    )
    eq(
      [q.vars.map((x) => x.join("=")), q.numbers.map((x) => x.join("="))],
      [
        ["o0=o", "n0=r", "o1=o", "n1=s"],
        ["p0=7", "p1=8"],
      ],
    )
    const st = { data: { pr0: { pullRequest: { state: "MERGED", headRefOid: "a1" } }, pr1: { pullRequest: null } }, errors: [{ message: "gone" }] }
    eq(
      Result.map(statesOf(st, 2), (xs) => xs.map((x) => x?.state ?? null)),
      Result.succeed(["merged", null]),
    )
    eq(statesOf({ errors: [{ message: "rate limited" }] }, 2), Result.fail("rate limited"))

    const raw =
      "test\tSet up job\t2026-11-01T01:02:03.0000000Z \u{feff}Runner\n" +
      "test\tRun tests\t2026-11-01T01:02:04.1234567Z ##[group]Run cargo test\n" +
      "test\tRun tests\t2026-11-01T01:02:04.1234567Z cargo test\n" +
      "test\tRun tests\t2026-11-01T01:02:04.1234567Z ##[endgroup]\n" +
      "test\tRun tests\t2026-11-01T01:02:05.0000000Z \u{1b}[31mFAILED\u{1b}[0m a::b\n" +
      "test\tRun tests\t2026-11-01T01:02:06.0000000Z ##[error]Process completed with exit code 101.\n\n"
    assert.strictEqual(
      logTail(raw),
      "--- Set up job ---\nRunner\n--- Run tests ---\nRun cargo test\ncargo test\nFAILED a::b\n##[error]Process completed with exit code 101.",
    )
    let tail = logTail(Array.from({ length: 500 }, (_, i) => `j\tBuild\t2026-11-01T01:02:03.0000000Z line ${i}\n`).join(""))
    assert.isTrue(tail.startsWith(`[${500 - LOG_LINES} earlier lines left out]\n--- Build ---\nline ${500 - LOG_LINES}\n`) && tail.endsWith("line 499"), tail)
    tail = logTail(Array.from({ length: 50 }, (_, i) => `j\tBuild\t${i}${"x".repeat(1000)}\n`).join(""))
    assert.isTrue(new TextEncoder().encode(tail).length < LOG_CHARS + 100 && tail.endsWith("…"), String(tail.length))
    assert.isTrue(tail.split("\n").every((l) => Array.from(l).length <= LOG_LINE_CHARS + 1))
    eq(
      [1, 2, 9].map((n) => Duration.toMillis(backoff(n))),
      [120_000, 240_000, 600_000],
    )

    for (const [input, want] of [
      [{ reviewDecision: "APPROVED", reviews: [] }, true],
      [{ reviewDecision: "CHANGES_REQUESTED", reviews: [review("a", "APPROVED")] }, false],
      [{ reviewDecision: "REVIEW_REQUIRED", reviews: [review("a", "APPROVED")] }, false],
      [{ reviewDecision: "", reviews: [review("a", "APPROVED"), review("a", "COMMENTED")] }, true],
      [{ reviews: [review("a", "APPROVED"), review("b", "CHANGES_REQUESTED")] }, false],
      [{ reviews: [review("b", "CHANGES_REQUESTED"), review("a", "APPROVED"), review("b", "APPROVED")] }, true],
      [{ reviews: [review("a", "APPROVED"), review("a", "DISMISSED")] }, false],
      [{ reviews: [review("x", "APPROVED", "CONTRIBUTOR")] }, false],
      [{ reviewDecision: null, reviews: [review("a", "COMMENTED")] }, false],
      [{ reviews: [] }, false],
    ] as const)
      assert.strictEqual(approvedByReviews(input), want)
  })
})
