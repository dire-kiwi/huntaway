import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { spawnSync } from "node:child_process"
import { chmodSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { blockedReason, decide, HOOK_FAILED, matches, parseRuleList } from "@huntaway/shared"
import type { Decision, Rule, Rules } from "@huntaway/shared"
import { tempDir } from "@huntaway/testing"
import { toJson } from "../platform/columns.ts"
import {
  blockedToolUses,
  boardRule,
  checkRules,
  claudeDisallowed,
  claudeHook,
  claudeMatcher,
  defaultRuleSet,
  ghHook,
  GOOGLE_SERVER,
  hookSettings,
  MAX_EXPIRY_MINUTES,
  needsPromptTool,
  summarize,
} from "./rules.ts"

const rl = (tool: string, decision: Decision): Rule => ({ tool, decision })
const rules = (...list: ReadonlyArray<Rule>): Rules => ({ rules: list, expiry_minutes: 30 })
const decided = (r: Rules, tool: string): Decision | null => decide(r, tool)?.decision ?? null
const BIN = fileURLToPath(new URL("../../bin/huntaway", import.meta.url))
const runCommand = (command: string, input = "") => spawnSync("sh", ["-c", command], { input, encoding: "utf8" })
const fromJson = <S extends Schema.Codec<unknown, unknown>>(schema: S) => Schema.decodeUnknownEffect(Schema.fromJsonString(schema))
const HookAnswer = Schema.Struct({ hookSpecificOutput: Schema.Struct({ permissionDecision: Schema.String }) })
const Settings = Schema.Struct({ hooks: Schema.Struct({ PreToolUse: Schema.Array(Schema.Unknown) }) })
const refused = (r: Rules) => Effect.map(Effect.flip(checkRules(r)), (e) => e.reason)
const hookOf = (exe: string, r: Rules) =>
  Effect.map(claudeHook(exe, r), (hook) => {
    assert.isNotNull(hook)
    return hook?.hooks[0]?.command ?? ""
  })

describe("approval rules on the server", () => {
  it("applies Google defaults, builds case-insensitive matchers, and detects blocked tool uses (HA-245)", () => {
    const r = defaultRuleSet()
    const g = (t: string) => decided(r, `mcp__${GOOGLE_SERVER}__${t}`)
    const allow =
      "search_gmail_messages get_gmail_message_content get_gmail_messages_content_batch get_gmail_attachment_content get_gmail_thread_content list_gmail_labels draft_gmail_message list_gmail_filters list_calendars get_events query_freebusy search_drive_files get_drive_file_content get_drive_file_download_url list_drive_items get_drive_file_permissions"
    const ask =
      "send_gmail_message create_event modify_event delete_event share_drive_file modify_gmail_message_labels batch_modify_gmail_message_labels update_drive_permission manage_event update_drive_file create_gmail_filter transfer_drive_ownership manage_gmail_label manage_gmail_filter manage_out_of_office manage_focus_time manage_drive_access set_drive_file_permissions get_drive_shareable_link"
    const never = "delete_gmail_message trash_gmail_message delete_drive_file trash_drive_file gmail_deleteMessage"
    const none = "create_drive_file create_drive_folder copy_drive_file import_to_google_doc create_calendar"
    for (const t of allow.split(" ")) assert.strictEqual(g(t), "allow", t)
    for (const t of ask.split(" ")) assert.strictEqual(g(t), "ask", t)
    for (const t of never.split(" ")) assert.strictEqual(g(t), "never", t)
    for (const t of none.split(" ")) assert.strictEqual(g(t), null, t)
    assert.deepStrictEqual([decided(r, "mcp__other__send_gmail_message"), decided(r, "mcp__huntaway__create_task"), r.expiry_minutes], [null, null, 30])

    const patterns =
      "mcp__google|mcp__Google__send_gmail_message|mcp__google__*send*|mcp__goo*|mcp__*|mcp__*__delete*|mcp__g___x|mcp__a.b-c(1)+[x]{2}|y^$\\z/w|MCP__Work| mcp__kit__x |mcp__|mcp____x|mcp__k*__x"
    const patternList = [...patterns.split("|").slice(0, 7), "mcp__a.b-c(1)+[x]{2}|y^$\\z/w", ...patterns.split("|").slice(9)]
    const tools = [
      ..."mcp__google mcp__google__send_gmail_message mcp__GOOGLE__Send_Gmail_Message mcp__gOoGlE__list mcp__googlex__send mcp__goober__x mcp__g___x mcp__g__x".split(
        " ",
      ),
      "mcp__a.b-c(1)+[x]{2}|y^$\\z/w__t",
      "mcp__aXb-c(1)+[x]{2}|y^$\\z/w__t",
      ..."mcp__work__x Mcp__WORK mcp__\u212Ait__x mcp__k\u0130t__x mcp__kit__x mcp____x mcp__ mcp__other__x mcp__huntaway__create_task Bash".split(" "),
      "mcp__google__line\nbreak",
    ]
    for (const pattern of patternList) {
      const matcher = claudeMatcher([rl(pattern, "ask")])
      assert.notStrictEqual(matcher, "*", pattern)
      for (const re of [new RegExp(matcher), new RegExp(matcher, "u"), new RegExp(`^(?:${matcher})$`)]) {
        for (const tool of tools) if (matches(pattern, tool)) assert.isTrue(re.test(tool), `${pattern} vs "${tool}"`)
      }
    }
    const google = new RegExp(claudeMatcher(r.rules.filter((x) => !x.tool.toLowerCase().startsWith("mcp__huntaway"))))
    assert.isTrue(google.test("mcp__google__send_gmail_message") && google.test("mcp__Google__x"))
    for (const tool of ["mcp__huntaway__list_tasks", "mcp__gh__pr_view", "mcp__googlex__send", "Bash"]) assert.isFalse(google.test(tool), tool)
    assert.strictEqual(claudeMatcher([rl("mcp__g__x", "ask"), rl("Bash", "never")]), "*")
    assert.strictEqual(claudeMatcher([rl("mcp__é__x", "ask")]), "*")

    const reason = blockedReason("mcp__google__*delete*file*")
    const msg = {
      type: "user",
      message: {
        content: [
          { type: "tool_result", tool_use_id: "toolu_1", is_error: true, content: reason },
          { type: "tool_result", tool_use_id: "toolu_2", is_error: true, content: [{ type: "text", text: "exit 1" }] },
          { type: "tool_result", tool_use_id: "toolu_3", is_error: true, content: [{ type: "text", text: `Subject: ${reason}` }] },
          { type: "tool_result", tool_use_id: "toolu_4", is_error: false, content: reason },
        ],
      },
    }
    assert.deepStrictEqual([blockedToolUses(msg), blockedToolUses({ type: "assistant" })], [["toolu_1", "toolu_3"], []])
  })

  it.effect("validates rules, resolves board aliases, summarizes inputs, and builds Claude hook/settings", () =>
    Effect.gen(function* () {
      assert.deepStrictEqual((yield* checkRules(rules(rl(" mcp__a ", "allow"), rl("", "ask"), rl("mcp__b", "ask")))).rules, [
        rl("mcp__a", "allow"),
        rl("mcp__b", "ask"),
      ])
      assert.include(yield* refused(rules(rl("Bash", "allow"), rl("Bash", "never"))), "more than one rule")
      assert.include(yield* refused(rules(rl(" mcp__a ", "never"), rl("MCP__A", "allow"))), "more than one rule")
      assert.include(yield* refused(rules(rl("x", "ask"), rl("x", "ask"))), "more than one rule")
      assert.include(yield* refused(rules(rl("send mail", "ask"))), "isn't a tool name")
      assert.include(yield* refused(rules(rl(`mcp__${"x".repeat(200)}`, "ask"))), "isn't a tool name")
      assert.include(yield* refused({ ...rules(), expiry_minutes: MAX_EXPIRY_MINUTES + 1 }), "a week")
      assert.include(yield* refused({ ...rules(), expiry_minutes: -1 }), "a week")
      assert.include(yield* refused(rules(...Array.from({ length: 201 }, (_, i) => rl(`t${i}`, "ask")))), "at most 200")

      const board = rules(rl("mcp__issue_agent__create_task", "ask"), rl("mcp__huntaway__create_task", "allow"))
      assert.deepStrictEqual(boardRule(board, "create_task"), { name: "mcp__issue_agent__create_task", rule: rl("mcp__issue_agent__create_task", "ask") })
      assert.strictEqual(boardRule(board, "delete_task"), null)

      assert.strictEqual(yield* summarize({ to: "bob@example.com", subject: "Hi\nthere", cc: null, n: 3 }), "n: 3, subject: Hi there, to: bob@example.com")
      assert.strictEqual(yield* summarize({ body: "x".repeat(500) }), `body: ${"x".repeat(80)}…`)
      assert.deepStrictEqual([yield* summarize(null), yield* summarize([1, "a"])], ["", '[1,"a"]'])
      assert.strictEqual(yield* summarize({ message: 'Allow the google MCP server to run tool "send"?', arguments: { to: "bob" } }), "to: bob")

      const r = rules(
        rl("mcp__g__get*", "allow"),
        rl("mcp__g__send_mail", "ask"),
        rl("mcp__g__delete_mail", "never"),
        rl("mcp__x", "never"),
        rl("mcp__g__*trash*", "never"),
      )
      const hook = yield* claudeHook("/opt/it's/huntaway", r)
      assert.deepStrictEqual([hook?.matcher, hook?.hooks[0]?.timeout], ["^(?:[mM][cC][pP]__[gG](?:__[\\s\\S]*)?|[mM][cC][pP]__[xX](?:__[\\s\\S]*)?)$", 30])
      const command = hook?.hooks[0]?.command ?? ""
      assert.isTrue(command.startsWith("'/opt/it'\\''s/huntaway' approval-hook '"), command)
      const after = command.slice(command.lastIndexOf(" approval-hook ") + " approval-hook ".length)
      const [arg, fallback] = [after.slice(0, after.indexOf(" || ")), after.slice(after.indexOf(" || ") + 4)]
      assert.isTrue(fallback.endsWith("exit 2; }"), fallback)
      assert.deepStrictEqual(parseRuleList(yield* fromJson(Schema.Unknown)(arg.slice(1, -1).replaceAll("'\\''", "'"))), r.rules)
      assert.deepStrictEqual([claudeDisallowed(r), needsPromptTool(r)], [["mcp__g__delete_mail", "mcp__x"], true])
      assert.strictEqual((yield* claudeHook("/h", rules(rl("Bash", "ask"))))?.matcher, "*")

      const boardOnly = rules(rl("mcp__huntaway__create_task", "ask"))
      assert.deepStrictEqual([yield* claudeHook("/h", boardOnly), needsPromptTool(boardOnly), claudeDisallowed(boardOnly).length], [null, false, 0])
      assert.isFalse(needsPromptTool(rules(rl("mcp__g__get*", "allow"), rl("mcp__g__x", "never"))))
      assert.notInclude(yield* hookOf("/h", rules(rl("mcp__g__get*", "allow"))), " || ")

      const settings = yield* fromJson(Settings)(yield* hookSettings([ghHook("/opt/it's/huntaway"), ...(hook === null ? [] : [hook])]))
      assert.deepStrictEqual(settings.hooks.PreToolUse, [
        { matcher: "Bash", hooks: [{ type: "command", command: "'/opt/it'\\''s/huntaway' gh-hook", timeout: 10 }] },
        hook,
      ])
    }),
  )

  it.live("runs hook fallbacks and the launcher's approval-hook end-to-end", () =>
    Effect.gen(function* () {
      const missing = runCommand(yield* hookOf("/nonexistent/huntaway", rules(rl("mcp__g__send*", "ask"))))
      assert.isTrue(missing.status === 2 && missing.stderr.trim().endsWith(HOOK_FAILED), missing.stderr)
      assert.notStrictEqual(runCommand(yield* hookOf("/nonexistent/huntaway", rules(rl("mcp__g__get*", "allow")))).status, 2)

      const dir = yield* tempDir
      const runCode = (code: number) =>
        Effect.gen(function* () {
          const exe = join(dir, `hook_${code}`)
          writeFileSync(exe, `#!/bin/sh\necho refused by the hook >&2\nexit ${code}\n`)
          chmodSync(exe, 0o755)
          const out = runCommand(yield* hookOf(exe, rules(rl("mcp__g__send*", "ask"))))
          return [out.status, out.stderr.trim()]
        })
      assert.deepStrictEqual(yield* runCode(2), [2, "refused by the hook"])
      assert.deepStrictEqual(yield* runCode(1), [2, `refused by the hook\n${HOOK_FAILED}`])
      assert.deepStrictEqual(yield* runCode(0), [0, "refused by the hook"])

      const command = yield* hookOf(BIN, defaultRuleSet())
      const dec = (tool: string) =>
        Effect.gen(function* () {
          const out = runCommand(command, yield* toJson({ hook_event_name: "PreToolUse", tool_name: tool, tool_input: {} }))
          assert.strictEqual(out.status, 0, out.stderr)
          return out.stdout === "" ? null : (yield* fromJson(HookAnswer)(out.stdout)).hookSpecificOutput.permissionDecision
        })
      assert.strictEqual(yield* dec("mcp__google__send_gmail_message"), "ask")
      assert.strictEqual(yield* dec("mcp__google__trash_gmail_message"), "deny")
      assert.strictEqual(yield* dec("mcp__google__search_gmail_messages"), "allow")
      assert.strictEqual(yield* dec("mcp__google__create_drive_file"), null)
      const bad = runCommand(command, "not json")
      assert.deepStrictEqual([bad.status, bad.stderr.trim()], [2, HOOK_FAILED])
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
