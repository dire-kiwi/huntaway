import { assert, describe, it } from "vite-plus/test"
import { BLOCKED, BOARD_SERVER_NAMES, decide, forMode, hookDecision, matches, parseRuleList } from "../src/approvalRules.ts"
import type { Decision, Rule, Rules } from "../src/approvalRules.ts"

const rule = (tool: string, decision: Decision): Rule => ({ tool, decision })
const rules = (list: ReadonlyArray<readonly [string, Decision]>): Rules => ({ rules: list.map(([t, d]) => rule(t, d)), expiry_minutes: 30 })
const decided = (r: Rules, tool: string): Decision | null => decide(r, tool)?.decision ?? null
const call = (tool: string) => ({ hook_event_name: "PreToolUse", tool_name: tool, tool_input: { to: "bob@example.com" } })

describe("approval rules", () => {
  it("board server names and unruled tools (questions and plans)", () => {
    assert.deepStrictEqual(BOARD_SERVER_NAMES, ["huntaway", "issue_agent", "issue-agent"])
    const all = rules([["*", "never"]])
    for (const t of ["AskUserQuestion", "request_user_input", "ExitPlanMode"]) assert.strictEqual(decided(all, t), null, t)
  })

  it("matches a tool, server prefix, or case-insensitive glob", () => {
    const yes: ReadonlyArray<readonly [string, string]> = [
      ["Bash", "Bash"],
      ["mcp__google__send_gmail_message", "mcp__google__send_gmail_message"],
      ["mcp__google", "mcp__google__send_gmail_message"],
      ["mcp__google__*delete*", "mcp__google__delete_event"],
      ["mcp__google__*Delete*", "mcp__google__gmail_deleteMessage"],
      ["mcp__*__send*", "mcp__mail__send_now"],
      ["*", "anything"],
      ["a*b*", "acbd"],
    ]
    const no: ReadonlyArray<readonly [string, string]> = [
      ["Bash", "BashOutput"],
      ["mcp__google", "mcp__googlemaps__search"],
      ["mcp__google__send", "mcp__google__send_gmail_message"],
      ["mcp__google__*delete*", "mcp__other__delete_event"],
      ["", "anything"],
      ["a*b", "acbd"],
    ]
    for (const [p, t] of yes) assert.isTrue(matches(p, t), `${p} ~ ${t}`)
    for (const [p, t] of no) assert.isFalse(matches(p, t), `${p} !~ ${t}`)
  })

  it("strongest matching rule decides, and plan mode drops allow rules", () => {
    const r = rules([
      ["mcp__google", "allow"],
      ["mcp__google__*send*", "ask"],
      ["mcp__google__*delete*", "never"],
    ])
    assert.strictEqual(decided(r, "mcp__google__search"), "allow")
    assert.strictEqual(decided(r, "mcp__google__send_mail"), "ask")
    assert.strictEqual(decided(r, "mcp__google__send_then_delete"), "never")
    assert.strictEqual(decided(r, "Bash"), null)
    const pm = rules([
      ["mcp__g__get*", "allow"],
      ["mcp__g__send*", "ask"],
      ["mcp__g__del*", "never"],
    ])
    assert.strictEqual(decided(forMode(pm, "plan"), "mcp__g__get_mail"), null)
    assert.strictEqual(decided(forMode(pm, "plan"), "mcp__g__send_mail"), "ask")
    assert.strictEqual(decided(forMode(pm, "default"), "mcp__g__get_mail"), "allow")
  })

  it("parses valid rule lists strictly and produces PreToolUse hook decisions", () => {
    assert.deepStrictEqual(parseRuleList([{ tool: "Bash", decision: "never", extra: 1 }]), [rule("Bash", "never")])
    for (const bad of [{ rules: [] }, [{ tool: "x" }], [{ tool: "x", decision: "maybe" }], [{ tool: 1, decision: "ask" }], "Bash", null])
      assert.strictEqual(parseRuleList(bad), null, JSON.stringify(bad))
    const r = rules([
      ["mcp__g__get*", "allow"],
      ["mcp__g__send*", "ask"],
      ["mcp__g__del*", "never"],
      ["mcp__huntaway__create_task", "ask"],
    ])
    const out = (tool: string) => hookDecision(r, call(tool))?.hookSpecificOutput.permissionDecision ?? null
    assert.strictEqual(out("mcp__g__get_mail"), "allow")
    assert.strictEqual(out("mcp__g__send_mail"), "ask")
    assert.strictEqual(out("mcp__g__delete_mail"), "deny")
    assert.strictEqual(out("mcp__g__other"), null)
    assert.strictEqual(out("mcp__huntaway__create_task"), null)
    const deny = hookDecision(r, call("mcp__g__delete_mail"))
    assert.isTrue((deny?.hookSpecificOutput.permissionDecisionReason ?? "").startsWith(`${BLOCKED} (never: mcp__g__del*)`))
    assert.strictEqual(deny?.hookSpecificOutput.hookEventName, "PreToolUse")
  })
})
