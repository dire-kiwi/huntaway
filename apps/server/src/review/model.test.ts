import { assert, describe, it } from "@effect/vitest"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Review, ReviewerRun } from "@huntaway/contracts"
import { LAST_MESSAGE_CHARS, REPLIES_CHARS, REPLY_CHARS, REPLY_CONTEXT_CHARS, review as reviewPrompt, userSaid } from "../prompts/review.ts"
import type { ReviewFacts, UserReplies } from "../prompts/review.ts"
import { summary as summaryPrompt } from "../prompts/summary.ts"
import type { SummaryFacts } from "../prompts/summary.ts"
import { Outcome } from "../runs/Run.ts"
import { changesCode } from "./changesCode.ts"
import * as M from "./model.ts"

const [AT, LATER] = [Timestamp.make("2026-11-12T00:00:00.000Z"), Timestamp.make("2026-11-12T00:01:00.000Z")]
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)
const patch = <T extends object>(a: T, b: Partial<T>): T => Object.assign({}, a, b)
const t = (n: number) => TaskId.make(`r${n}`)
const PASS = { verdict: "pass" as const, summary: "", serious_issues: [] }
const BASE_REVIEW: Review = {
  thread_id: t(0),
  state: "running",
  head: "abc",
  summary: null,
  issues: [],
  fixes: 0,
  extra_rounds: 0,
  updated_at: AT,
  reviewers: [],
}
const reviewing = (n: number, over: Partial<Review> = {}): Review =>
  patch(BASE_REVIEW, {
    reviewers: Array.from({ length: n }, (_, i): ReviewerRun => ({ thread_id: t(i), label: `r${i}`, state: "running", summary: null, issues: [] })),
    ...over,
  })
const parts = (first: ReviewerRun["state"], second: ReviewerRun["state"]) =>
  reviewing(2).reviewers.map((p, i): ReviewerRun => patch(p, { state: i === 0 ? first : second }))
const submitAndEnd = (
  r: Review,
  thread: TaskId,
  args: Parameters<typeof M.submission>[0] | null,
  outcome: Outcome = Outcome.ok,
  attention: string | null = null,
) => M.endPart(args === null ? r : M.submitted(r, thread, M.submission(args), AT), thread, M.reviewerEnd(outcome, attention), LATER)
const at = (text: string) => (s: string) => {
  const i = text.indexOf(s)
  assert.isAtLeast(i, 0, `"${s}" not in ${text}`)
  return i
}

describe("combining reviewers' parts", () => {
  it("the review waits for every reviewer and combines their issues", () => {
    let r: Review | null = submitAndEnd(reviewing(3), t(0), { verdict: "pass", summary: "Looks good.", serious_issues: [] })
    eq([r?.state, r?.reviewers[0]?.state], ["running", "passed"])
    r = submitAndEnd(r ?? reviewing(0), t(1), { verdict: "needs_fixes", summary: "One bug.", serious_issues: ["the bug"] })
    is(r?.state, "running")
    r = submitAndEnd(r ?? reviewing(0), t(2), null, Outcome.failed("boom\nmore"))
    eq([r?.state, r?.issues, r?.reviewers.map((p) => p.state)], ["issues", ["(r1) the bug"], ["passed", "issues", "failed"]])
    eq([r?.reviewers[2]?.summary, r?.updated_at, M.endPart(r, t(0), M.reviewerEnd(Outcome.ok, null), LATER)], ["The review failed: boom", LATER, null])
    const summary = r?.summary ?? ""
    assert.isTrue(summary.includes("**r0:** Looks good.") && summary.includes("**r1:** One bug."), summary)
  })

  it("a review passes when every reviewer passes, and a pass ends the rounds added to a cycle of fixes", () => {
    let r: Review | null = reviewing(2, { fixes: 3, extra_rounds: 2 })
    for (const i of [0, 1]) r = submitAndEnd(r ?? reviewing(0), t(i), PASS)
    eq([r?.state, r?.issues, r?.fixes, r?.extra_rounds, r?.summary], ["passed", [], 0, 0, null])
  })

  it("a part ends as its run did: stopped, failed, asked, without a verdict", () => {
    const part: ReviewerRun = { thread_id: t(0), label: "", state: "running", summary: "s", issues: [], verdict: "pass" }
    const { verdict: _v, ...none } = part
    eq(M.reviewerEnd(Outcome.cancelled, null)(part), { state: "stopped", summary: "The review was stopped." })
    eq(M.reviewerEnd(Outcome.ok, "Which one?")(part), { state: "failed", summary: "The reviewer asked: Which one?" })
    eq(M.reviewerEnd(Outcome.ok, null)(none), { state: "failed", summary: "The reviewer finished without submitting a verdict." })
    eq(M.reviewerEnd(Outcome.ok, null)(patch(part, { verdict: "issues" })), { state: "issues", summary: "s" })
    eq(
      [M.combine(reviewing(2, { reviewers: parts("stopped", "stopped") })).state, M.combine(reviewing(2, { reviewers: parts("stopped", "failed") })).state],
      ["stopped", "failed"],
    )
  })

  it("a review from before several reviewers still finishes", () => {
    const old = reviewing(0, { thread_id: t(7), verdict: "pass", summary: "Fine." })
    eq(M.withParts(old).reviewers, [{ thread_id: t(7), label: "", state: "running", summary: "Fine.", issues: [], verdict: "pass" }])
    const r = M.endPart(old, t(7), M.reviewerEnd(Outcome.ok, null), LATER)
    eq([r?.state, r?.summary], ["passed", "Fine."])
  })

  it("superseding stops every reviewer still running", () => {
    const stopped = M.stopReview(submitAndEnd(reviewing(2), t(0), PASS), "Stopped by the user.", LATER)
    eq(
      [stopped?.running, stopped?.review.state, stopped?.review.summary, stopped?.review.reviewers.map((p) => p.state)],
      [[t(1)], "stopped", "Stopped by the user.", ["passed", "stopped"]],
    )
    eq(
      [M.endPart(stopped?.review ?? null, t(1), M.reviewerEnd(Outcome.cancelled, null), LATER), M.stopReview(stopped?.review ?? null, "again", LATER)],
      [null, null],
    )
  })

  it("reviewers are labelled by config, model and effort", () => {
    eq([M.label("Codex", "gpt-5", "high"), M.label(null, null, null)], ["Codex · gpt-5 · high", "Claude"])
  })
})

describe("what a submission records", () => {
  it("counts issues as submit does", () => {
    eq(M.submission({ verdict: "pass", serious_issues: [] }).issues, [])
    eq(M.submission({ verdict: "needs_fixes", serious_issues: ["a", " ", "b "] }).issues, ["a", "b"])
    eq(M.submission({ verdict: "needs_fixes", summary: " A bug. ", serious_issues: [] }), {
      summary: "A bug.",
      verdict: "issues",
      issues: ["A bug."],
      minor: null,
    })
    eq(M.submission({ verdict: "needs_fixes", serious_issues: [] }).issues, [
      "The reviewer asked for fixes without saying what they are; see the review thread.",
    ])
    eq(M.submission({ verdict: "pass", serious_issues: [], minor_issues: ["x", ""] }).minor, ["x"])
  })

  it("tells summaries that mention minor issues", () => {
    for (const s of ["One minor issue: the label is cut off.", "Nits: rename `x`.", "A few suggestions, none blocking."]) assert.isTrue(M.mentionsMinor(s), s)
    for (const s of [
      "No minor issues either.",
      "I didn't find any minor problems or nits worth raising, nor any suggestions.",
      "Everything checks out; tests pass.",
      "Dominoes fell",
    ])
      assert.isFalse(M.mentionsMinor(s), s)
  })
})

const reason = (d: ReturnType<typeof M.decideExtend>) => (d._tag === "Refused" ? d.reason : null)
const found = (fixes: number): Review => reviewing(1, { state: "issues", issues: ["still"], fixes, extra_rounds: 2 })

describe("rounds of fixes", () => {
  const inReview = { status: "in_progress" as const, running: false }

  it("the extra rounds of fixes count until they're used up", () => {
    const sent = M.decideIssues(inReview, found(3), 2)
    is(sent._tag === "SendFixes" ? sent.review.fixes : null, 4)
    eq(M.decideIssues(inReview, found(4), 2), { _tag: "OutOfRounds", reason: "The review found 1 serious issue after 4 rounds of fixes" })
    eq(M.decideIssues(inReview, patch(found(1), { extra_rounds: 0 }), 1), {
      _tag: "OutOfRounds",
      reason: "The review found 1 serious issue after a round of fixes",
    })
    for (const s of [
      { status: "in_review" as const, running: false },
      { status: "done" as const, running: false },
      { ...inReview, running: true },
    ])
      eq(M.decideIssues(s, found(0), 2), { _tag: "MovedOn" })
  })

  it("only a review with issues left after its rounds can be extended, by the project's rounds (at least one)", () => {
    const task = { status: "needs_attention" as const, merging: false, running: false }
    const out = patch(found(2), { extra_rounds: 0 })
    const extended = M.decideExtend({ ...task, review: out }, 2)
    const none = M.decideExtend({ ...task, review: patch(found(0), { extra_rounds: 0 }) }, 0)
    eq(extended._tag === "Extended" ? [extended.review.fixes, extended.review.extra_rounds, extended.more] : null, [3, 2, 2])
    eq(none._tag === "Extended" ? [none.review.fixes, none.review.extra_rounds] : null, [1, 1])
    for (const [over, want] of [
      [{ review: patch(out, { fixes: 1 }) }, "the task hasn't used up its rounds of fixes"],
      [{ review: patch(out, { state: "passed" }) }, "the task's latest review didn't find issues to fix"],
      [{ review: null }, "the task's latest review didn't find issues to fix"],
      [{ running: true, review: out }, "the agent is working on the task; wait for it to finish or stop it"],
      [{ merging: true, review: out }, "the task is done or merging; move it to another column first"],
    ] as const)
      is(reason(M.decideExtend({ ...task, ...over }, 2)), want)
  })
})

describe("summaries", () => {
  it("a summary ends with what its summarizer wrote since it was asked", () => {
    eq(M.summaryEnd(Outcome.ok, null, "  ## What changed\n\nA fix.  "), { state: "done", text: "## What changed\n\nA fix." })
    is(M.summaryEnd(Outcome.ok, null, null).state, "failed")
    eq(M.summaryEnd(Outcome.cancelled, null, "x"), { state: "stopped", text: "The summary was stopped." })
    eq(M.summaryEnd(Outcome.failed("boom"), null, "x"), { state: "failed", text: "The summary failed: boom" })
    eq(M.summaryEnd(Outcome.ok, "Which?", "x"), { state: "failed", text: "The summarizer asked: Which?" })
  })

  it("only the summaries being written are stopped", () => {
    const s = (id: number, state: "running" | "done") => ({ thread_id: t(id), label: "", state, head: "abc", text: null, updated_at: AT })
    const stopped = M.stopSummaries([s(0, "done"), s(1, "running")], "Stopped by the user.", LATER)
    eq(
      stopped?.summaries.map((x) => `${x.state}:${x.text}`),
      ["done:null", "stopped:Stopped by the user."],
    )
    eq([stopped?.running, M.stopSummaries(stopped?.summaries ?? [], "again", LATER)], [[t(1)], null])
  })

  it("a summarizer's thread is told apart by its name, prompt and skills", () => {
    is(M.variantKey({ claude_config_id: null, model: "haiku", effort: null }), "")
    const skilled = { claude_config_id: null, model: null, effort: null, name: " Skilled ", skills: ["tldr"], prompt: "Be brief." }
    is(M.variantKey(skilled), '{"name":"Skilled","prompt":"Be brief.","skills":["tldr"]}')
  })
})

const BASE_FACTS = { key: "X-1", title: "Fix it", description: "", pr_url: null, branch: "ia/x-1", base: "master", commit: "abc" }
const facts = (over: Partial<ReviewFacts> = {}): ReviewFacts => ({
  ...BASE_FACTS,
  work: { kind: "branch", own_start: false },
  fixed: [],
  replies: { replies: [], earlier: 0 },
  instructions: "Check the docs too.",
  ...over,
})
const summaryFacts = (over: Partial<SummaryFacts> = {}): SummaryFacts => ({
  ...BASE_FACTS,
  review: "Looks good.",
  elsewhere: false,
  own_start: false,
  last_message: null,
  prompt: null,
  skills: [],
  codex: false,
  ...over,
})

describe("what a reviewer is asked", () => {
  it("the project's instructions go between where the work is and how to report", () => {
    const pos = at(reviewPrompt(facts({ fixed: ["the bug"] })))
    assert.isTrue(pos("`pr_view` tool (pr `ia/x-1`)") < pos("Check the docs too.") && pos("Check the docs too.") < pos("call `submit_review` once"))
    assert.isTrue(pos("submit_review") < pos("- the bug"))
  })

  it("what the user decided goes before the instructions", () => {
    const replies: UserReplies = {
      replies: [
        ["Should it be A or B?\nB is faster.", "A, the gap is fine"],
        [null, "thanks"],
      ],
      earlier: 0,
    }
    const pos = at(reviewPrompt(facts({ replies })))
    assert.isTrue(pos("`pr_view`") < pos("decisions they made there stand") && pos("decisions they made") < pos("Check the docs too."))
    assert.isTrue(pos("The agent:\n\n> Should it be A or B?\n> B is faster.\n\nThe user:\n\n> A, the gap is fine\n") < pos("The user:\n\n> thanks"))
    assert.isFalse(reviewPrompt(facts()).includes("decisions they made"))
  })

  it("what the user said is cut to the latest", () => {
    const long = "x".repeat(REPLY_CHARS + 10)
    let text = userSaid([[`${"y".repeat(REPLY_CONTEXT_CHARS)} the question?`, long]], false)
    assert.isTrue(text.includes(`> ${"x".repeat(REPLY_CHARS)} [...]\n`) && !text.includes(long))
    assert.isTrue(text.includes("> [...] y") && text.includes("the question?") && !text.includes("y".repeat(REPLY_CONTEXT_CHARS)))
    const many = Array.from({ length: 20 }, (_, i) => [null, `message ${i} ${"z".repeat(REPLY_CHARS - 20)}`] as const)
    text = userSaid(many, false)
    assert.isTrue(text.length < REPLIES_CHARS + 1000 && text.includes("message 19") && !text.includes("message 0 "))
    const pos = at(text)
    assert.isTrue(pos("[Earlier messages left out.]") < pos("message 18") && pos("message 18") < pos("message 19"))
    is(userSaid([], false), "")
    text = userSaid(many.slice(18), true)
    assert.isTrue(text.includes("[Earlier messages left out.]\n\nThe user:\n\n> message 18") && text.includes("message 19"), text)
    assert.isFalse(userSaid(many.slice(18), false).includes("left out"))
  })

  it("work done elsewhere is found from the agent's last message and pull request", () => {
    let text = reviewPrompt(
      facts({
        title: "Pin images",
        pr_url: "https://github.com/o/deploy/pull/4",
        work: { kind: "elsewhere", last_message: "Done in o/deploy#4.\nBoth images build." },
      }),
    )
    const pos = at(text)
    assert.isFalse(text.includes("ia/x-1`)"))
    assert.isTrue(pos("no commits of its own") < pos("https://github.com/o/deploy/pull/4") && pos("pull/4") < pos("`pr_diff` tools with its URL"))
    assert.isTrue(pos("> Done in o/deploy#4.\n> Both images build.") < pos("Check the docs too.") && pos("Check the docs too.") < pos("submit_review"))
    text = reviewPrompt(facts({ base: null, instructions: "", work: { kind: "elsewhere", last_message: "x".repeat(LAST_MESSAGE_CHARS + 10) } }))
    assert.isTrue(text.includes(`> ${"x".repeat(LAST_MESSAGE_CHARS)} [...]`))
  })
})

describe("what a summarizer is asked", () => {
  it("the prompt locates the work and asks for only the summary", () => {
    let text = summaryPrompt(summaryFacts())
    const wants = ['task X-1: "Fix it"', "`pr_view` tool (pr `ia/x-1`)", "`git diff master...HEAD`", "> Looks good.", "end your turn with only the summary"]
    for (const want of wants) assert.isTrue(text.includes(want), `"${want}" not in ${text}`)
    text = summaryPrompt(summaryFacts({ elsewhere: true, last_message: "Done in o/deploy#4." }))
    assert.isTrue(text.includes("no commits of its own") && text.includes("> Done in o/deploy#4."), text)
    assert.isFalse(text.includes("skill"), text)
  })

  it("the prompt asks for a summarizer's skills and prompt", () => {
    const text = summaryPrompt(summaryFacts({ skills: ["tldr", "changelog"], prompt: "  Two bullets, no more.  " }))
    assert.isTrue(text.includes("these skills while you write the summary: `/tldr`, `/changelog` (invoke each with the `Skill` tool)"), text)
    assert.isTrue(text.includes("Write it as they ask:\n\nTwo bullets, no more.\n") && !text.includes("Write it in Markdown, briefly"), text)
    assert.isTrue(text.includes("end your turn with only the summary"), text)
    const codex = summaryPrompt(summaryFacts({ skills: ["tldr"], codex: true }))
    assert.isTrue(codex.includes("this skill while you write the summary: `$tldr`.") && codex.includes("Write it in Markdown, briefly"), codex)
  })
})

const call = (name: string, command = "") => ({ name, input: { command } })

describe("did the agent change code", () => {
  const ok = { type: "tool_result" as const, tool_use_id: "t", content: "", is_error: false }
  const failed = (content: string) => ({ ...ok, is_error: true, content })

  it("edits change code and reads don't", () => {
    eq([changesCode(call("Edit"), ok), changesCode(call("ApplyPatch"), ok), changesCode({ name: "Read", input: { file_path: "a" } }, ok)], [true, true, false])
  })

  it("failed edits don't change code, but failed shell writes may have", () => {
    const write = call("Bash", "sed -i 's/old/new/' /src/deploy/src/main.rs && false")
    const cases: ReadonlyArray<readonly [Parameters<typeof changesCode>[0], Parameters<typeof changesCode>[1], boolean]> = [
      [call("ApplyPatch"), failed("The change was declined."), false],
      [call("Edit"), failed("String to replace not found"), false],
      [call("Write"), null, false],
      [write, failed("(exit code 1)"), true],
      [write, null, true],
      [write, failed("The command was declined."), false],
      [write, failed("The user denied this action."), false],
      [call("Bash", "git log -3 > /tmp/log"), ok, false],
      [call("Bash", "git -C '../deploy repo' commit -am x"), ok, true],
    ]
    for (const [c, res, want] of cases) is(changesCode(c, res), want)
  })
})
