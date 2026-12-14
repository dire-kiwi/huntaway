import { assert, layer } from "@effect/vitest"
import { Effect, Stream } from "effect"
import { ProfileId, RequestId } from "@huntaway/contracts"
import type { BoardEvent } from "@huntaway/contracts"
import { blockedReason } from "@huntaway/shared"
import type { Decision, Rule } from "@huntaway/shared"
import { TestBoard } from "@huntaway/testing"
import { Events } from "../platform/Events.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { ApprovalRules } from "./ApprovalRules.ts"
import { blockedToolUses, defaultRuleSet } from "./rules.ts"
import { errorTag, insertTask } from "./tests/helpers.ts"

const rule = (tool: string, decision: Decision): Rule => ({ tool, decision })
const board = (name: string) =>
  Effect.gen(function* () {
    const profile = (yield* (yield* Profiles).create({ name })).id
    const assistant = yield* insertTask({ id: `${name}-assistant`, profile_id: profile, task_type: "assistant", number: 1 })
    const child = yield* insertTask({ id: `${name}-child`, profile_id: profile, parent_id: assistant.id, number: 2 })
    const other = yield* insertTask({ id: `${name}-other`, profile_id: profile, number: 3 })
    return { profile, assistant, child, other }
  })

layer(TestBoard())("ApprovalRules", (it) => {
  it.effect("applies to assistant/child threads, validates duplicates, decides by mode/aliases, and emits view events", () =>
    Effect.gen(function* () {
      const rules = yield* ApprovalRules
      const { profile, assistant, child, other } = yield* board("holds")
      assert.deepStrictEqual(
        [yield* rules.forTask(assistant), yield* rules.forTask(child), yield* rules.forTask(other)],
        [defaultRuleSet(), defaultRuleSet(), null],
      )

      const refused = yield* Effect.flip(rules.set(profile, { rules: [rule("Bash", "allow"), rule("bash", "never")] }))
      assert.strictEqual(refused._tag, "Invalid")
      if (refused._tag === "Invalid") assert.include(refused.reason, "more than one rule")
      let v = yield* rules.get(profile)
      assert.deepStrictEqual(
        [v.is_default, v.expiry_minutes, v.board_server, v.google_server, v.create_task_tools],
        [true, 30, "huntaway", "google", ["create_task"]],
      )
      assert.deepStrictEqual(v.rules, v.defaults.rules)

      const mine = [rule("mcp__g__get*", "allow"), rule("mcp__g__send*", "ask"), rule("mcp__issue_agent__delete_task", "never"), rule("Bash", "never")]
      yield* rules.set(profile, { rules: mine })
      assert.deepStrictEqual([yield* rules.forTask(child), (yield* rules.get(profile)).rules], [{ rules: mine, expiry_minutes: 30 }, mine])
      assert.deepStrictEqual(yield* rules.decide(assistant, "mcp__g__get_mail", "default"), rule("mcp__g__get*", "allow"))
      assert.deepStrictEqual(
        [
          yield* rules.decide(assistant, "mcp__g__get_mail", "plan"),
          yield* rules.decide(assistant, "AskUserQuestion", "default"),
          yield* rules.decide(other, "mcp__g__send_mail", "default"),
        ],
        [null, null, null],
      )
      assert.deepStrictEqual(yield* rules.decide(assistant, "mcp__g__send_mail", "plan"), rule("mcp__g__send*", "ask"))
      assert.strictEqual((yield* rules.decide(assistant, "Bash", "default"))?.decision, "never")
      assert.deepStrictEqual(yield* rules.decideBoardTool(assistant, "delete_task"), {
        name: "mcp__issue_agent__delete_task",
        rule: rule("mcp__issue_agent__delete_task", "never"),
      })
      assert.strictEqual(yield* rules.decideBoardTool(other, "delete_task"), null)

      const { profile: vp } = yield* board("view")
      const watch = yield* (yield* Events).watch(undefined)
      v = yield* rules.set(vp, { expiry_minutes: 0 })
      assert.deepStrictEqual([v.is_default, v.expiry_minutes, v.rules.length], [false, 0, v.defaults.rules.length])
      assert.strictEqual(yield* errorTag(rules.set(vp, { expiry_minutes: 7 * 24 * 60 + 1 })), "Invalid")
      assert.strictEqual(yield* errorTag(rules.set(vp, { expiry_minutes: -1 })), "Invalid")
      assert.isTrue((yield* rules.set(vp, { reset: true })).is_default)
      assert.deepStrictEqual(yield* rules.rules(vp), defaultRuleSet())
      const seen = yield* watch.live.pipe(Stream.take(2), Stream.runCollect)
      assert.deepStrictEqual(
        seen.map((e: BoardEvent) => (e.type === "approval_rules" ? `${e.profile_id}:${e.rules.is_default}:${e.rules.expiry_minutes}` : e.type)),
        [`${vp}:false:0`, `${vp}:true:30`],
      )

      const nope = ProfileId.make("nope")
      assert.deepStrictEqual(
        [yield* errorTag(rules.get(nope)), yield* errorTag(rules.set(nope, { reset: true })), yield* errorTag(rules.log({ profile_id: nope }))],
        ["ProfileNotFound", "ProfileNotFound", "ProfileNotFound"],
      )
    }).pipe(Effect.scoped),
  )

  it.effect("logs only hook-blocked calls and settles pending asks per profile, newest first", () =>
    Effect.gen(function* () {
      const rules = yield* ApprovalRules
      const { profile, assistant, other } = yield* board("blocked")
      const { profile: someone } = yield* board("someone")
      const reason = blockedReason("mcp__google__*delete*file*")
      const results = {
        type: "user",
        message: {
          content: [
            { type: "tool_result", tool_use_id: "toolu_1", is_error: true, content: reason },
            { type: "tool_result", tool_use_id: "toolu_2", is_error: true, content: [{ type: "text", text: "exit 1" }] },
          ],
        },
      }
      assert.deepStrictEqual(blockedToolUses(results), ["toolu_1"])
      yield* rules.blocked(assistant, "mcp__google__delete_drive_file", { file_id: "f1" })
      yield* rules.set(profile, { rules: [...defaultRuleSet().rules, rule("mcp__huntaway__delete_task", "never")] })
      yield* rules.blocked(assistant, "mcp__google__search_gmail_messages", {})
      yield* rules.blocked(assistant, "mcp__huntaway__delete_task", {})
      yield* rules.blocked(other, "mcp__google__delete_drive_file", {})
      assert.deepStrictEqual(
        (yield* rules.log({ profile_id: profile, limit: 10 })).map((a) => [
          a.task_id,
          a.tool_name,
          a.summary,
          a.rule,
          a.decision,
          a.outcome,
          a.answered_by,
          a.decided_at !== null,
        ]),
        [[assistant.id, "mcp__google__delete_drive_file", "file_id: f1", "mcp__google__*delete*file*", "never", "blocked", "rule", true]],
      )

      const watch = yield* (yield* Events).watch(undefined)
      const request = RequestId.make("req-1")
      const askRule = { tool: "mcp__g__send*", decision: "ask" as const }
      const asked = yield* rules.record({ task: assistant, tool: "mcp__g__send_mail", input: { to: "bob" }, rule: askRule, result: { request } })
      assert.deepStrictEqual([asked.outcome, asked.answered_by, asked.decided_at, asked.request_id], ["pending", null, null, request])
      yield* rules.record({ task: assistant, tool: "mcp__g__send_other", input: {}, rule: askRule, result: { outcome: "denied", by: "mode" } })
      yield* rules.settle(request, "allowed", "user")
      yield* rules.settle(request, "expired", "expiry")
      const seen = yield* watch.live.pipe(Stream.take(3), Stream.runCollect)
      assert.deepStrictEqual(
        seen.map((e: BoardEvent) => (e.type === "approval_log" ? `${e.profile_id}:${e.task_id}:${e.action.tool_name}:${e.action.outcome}` : e.type)),
        [
          `${profile}:${assistant.id}:mcp__g__send_mail:pending`,
          `${profile}:${assistant.id}:mcp__g__send_other:denied`,
          `${profile}:${assistant.id}:mcp__g__send_mail:allowed`,
        ],
      )
      assert.deepStrictEqual(
        (yield* rules.log({ profile_id: profile })).slice(0, 2).map((a) => `${a.tool_name}:${a.outcome}:${a.answered_by}`),
        ["mcp__g__send_other:denied:mode", "mcp__g__send_mail:allowed:user"],
      )
      assert.deepStrictEqual([yield* rules.log({ profile_id: someone, limit: 5 }), (yield* rules.log({ profile_id: profile, limit: 1 })).length], [[], 1])
    }).pipe(Effect.scoped),
  )
})
