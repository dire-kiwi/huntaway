import { assert, describe, it } from "@effect/vitest"
import { RunId } from "@huntaway/contracts"
import type { Steer } from "@huntaway/contracts"
import { AGENT_CHARS, beginRefresh, clean, endRefresh, MESSAGE_CHARS, MESSAGES, newTitle, noRefreshes, refreshInput, worthAsking } from "./text.ts"
import type { RefreshTask } from "./text.ts"

const count = (s: string, w: string) => s.split(w).length - 1
const steer = (text: string, from_agent: boolean): Steer => ({ id: text, text, from_agent, run_id: RunId.make("r"), written: true })
const msg = (a: string | null, b: string) => [a, b] as const

describe("titles' text", () => {
  it("builds refreshInput with agent questions, caps messages, and deduplicates repeated turns", () => {
    let task: RefreshTask = {
      title: "Fix login",
      description: "The login page 500s",
      steering: [steer("and the logout page", false), steer("from another agent", true)],
      queued_user_text: "then deploy it",
    }
    const q = `${"x".repeat(400)}Should I fix the session too?`
    assert.strictEqual(
      refreshInput(task, [msg(null, "Use the new API"), msg(q, "Yes")], "Merged. What next?", 0),
      `<title>Fix login</title>\n\n<task>\nThe login page 500s\n</task>\n\n<message>\nUse the new API\n</message>\n\n<message>\n<agent>…${"x".repeat(AGENT_CHARS - 29)}Should I fix the session too?</agent>\nYes\n</message>\n\n<message>\n<agent>Merged. What next?</agent>\nand the logout page\n</message>\n\n<message>\nthen deploy it\n</message>\n`,
    )

    const many = Array.from({ length: MESSAGES + 5 }, (_, i) => msg(null, `${i}${"y".repeat(MESSAGE_CHARS)}`))
    task = { ...task, steering: [], queued_user_text: null }
    const input = refreshInput(task, many, null, 0)
    assert.strictEqual(refreshInput(task, many.slice(5), null, 5), input)
    assert.isTrue(input.includes("(5 earlier messages left out)") && !input.includes("\n4y") && input.includes("\n5y"), input)
    assert.isTrue(input.includes(`\n34${"y".repeat(MESSAGE_CHARS - 2)}…\n</message>`), input)

    const dup: RefreshTask = { title: "Fix login", description: "", steering: [], queued_user_text: "wrong browser " }
    assert.strictEqual(count(refreshInput(dup, [msg(null, "wrong browser")], null, 0), "wrong browser"), 1)
    assert.strictEqual(count(refreshInput(dup, [msg(null, "wrong browser"), msg(null, "wrong browser")], null, 0), "wrong browser"), 1)

    const replies = [msg("A: add a cache; B: add search", "Use option B"), msg("A: keep the index; B: replace it", "Use option B")]
    const distinct = refreshInput({ ...dup, queued_user_text: null }, replies, null, 0)
    assert.isTrue(count(distinct, "Use option B") === 2 && distinct.includes("<agent>A: keep the index; B: replace it</agent>\nUse option B"), distinct)
    const queued = refreshInput({ ...dup, queued_user_text: "Use option B" }, replies.slice(0, 1), "A: keep the index; B: replace it", 0)
    assert.isTrue(count(queued, "Use option B") === 2 && queued.includes("<agent>A: keep the index; B: replace it</agent>\nUse option B"), queued)
  })

  it("cleans replies, filters keep-sentences (HA-196), checks worthAsking, and tracks refresh generations", () => {
    assert.strictEqual(clean('"Generate task titles with Haiku."\n'), "Generate task titles with Haiku")
    assert.strictEqual(clean("Title: **Add login**"), "Add login")
    assert.strictEqual(clean("Wire the flow to call `claude -p` for the title."), "Wire the flow to call `claude -p` for the title")
    assert.strictEqual(clean("Keep the task title “Say hello”"), "Keep the task title “Say hello")

    assert.strictEqual(newTitle("Add a logout button", "Fix login"), "Add a logout button")
    for (const r of ["KEEP", "Keep.", "`KEEP`", "", "Agent-controlled project settings with approval gate, no delete and a sturdier update"]) {
      assert.strictEqual(newTitle(clean(r), "Fix login"), null, r)
    }
    const keepReplies = [
      "Keep the task title “Say hello”.|Keep the task title “Say hello”|KEEP: the title still fits|KEEP — nothing changed|Keep the current title",
      "Keep the task's title unchanged|Keep it as is|Keep “Say hello”|Keep the title as “Say hello”|Keep the existing title 'Say hello' unchanged",
      "The title still fits|The current title is fine|No change|Keep “Say hello” as the title|Keep the title unchanged: “Say hello”",
      "Keep the title as is: Say hello|The title “Say hello” still fits|Keep as is|Keep unchanged|Title unchanged|Unchanged|No changes|No changes needed|No title change",
    ].flatMap((s) => s.split("|"))
    for (const r of keepReplies) assert.strictEqual(newTitle(clean(r), "Say hello"), null, r)

    const validTitles = [
      msg("Keep sessions alive after logout", "Fix login"),
      msg("Keep the title bar visible on scroll", "Fix the header"),
      msg("Keep the task title in sync with the branch", "Rename branches"),
      msg("Keep dark mode in sync across tabs", "Dark mode"),
      msg("Keep it simple", "Fix login"),
      msg("Keeper of the logs", "Fix login"),
      msg("Keep the task list sorted", "Say hello"),
      msg("Say hello in French", "Say hello"),
    ]
    for (const [r, current] of validTitles) assert.strictEqual(newTitle(clean(r ?? ""), current), r)

    assert.isFalse(worthAsking("  https://example.com/shot.png\n") || worthAsking("Attached files:\n- /data/attachments/0123/shot.png") || worthAsking(""))
    assert.isTrue(worthAsking("see https://example.com/shot.png") && worthAsking("Make it blue\n\nAttached files:\n- /data/attachments/0123/shot.png"))

    let s = noRefreshes
    const [a, s1] = beginRefresh(s, "t")
    const [b, s2] = beginRefresh(s1, "t")
    let latest: boolean
    ;[latest, s] = endRefresh(s2, "t", b)
    assert.isTrue(latest)
    const [c, s3] = beginRefresh(s, "t")
    ;[latest, s] = endRefresh(s3, "t", a)
    assert.isFalse(latest, "A is out of date")
    ;[latest, s] = endRefresh(s, "t", c)
    assert.isTrue(latest, "C is the latest")
    assert.isFalse(endRefresh(s, "t", c)[0])
  })
})
