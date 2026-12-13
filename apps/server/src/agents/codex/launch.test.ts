import { assert, describe, it } from "@effect/vitest"
import { TaskId } from "@huntaway/contracts"
import { Effect } from "effect"
import { noRunTools } from "../claude/access.ts"
import { codexLaunch, REVIEW_SANDBOX_NOTE } from "./launch.ts"
import type { CodexLaunchInput } from "./launch.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const launch = (fields: Partial<CodexLaunchInput> = {}) =>
  codexLaunch({
    run: "r1",
    runDir: "/data/runs/r1",
    kind: "prompt",
    task: { id: TaskId.make("t1"), kind: "task", session_id: null },
    cwd: "/w",
    exe: "/opt/huntaway/bin/huntaway",
    codexBin: "codex",
    home: "/home/me",
    configDir: "~/.codex-work",
    tmp: "/tmp/ha/t1",
    model: null,
    effort: null,
    permissionMode: "default",
    rules: null,
    tools: noRunTools,
    served: { gh: true, desktop: false },
    githubAccount: null,
    systemPrompt: "You are an agent.",
    prompt: "Do it.",
    promptId: "p1",
    gitDir: "/w/.git",
    cacheDirs: ["/home/me/.cache"],
    documentsDir: null,
    reviewFilesystem: null,
    sessionBoardTools: false,
    revertBeforeTurn: null,
    configOverrides: [],
    mcp: {
      url: "http://127.0.0.1:1/api/mcp/r1/",
      secret: "s",
      manifest: { initializeResult: { instructions: "The board." }, toolsListResult: { tools: [{ name: "get_task" }] } },
    },
    ...fields,
  })

describe("a Codex run's launch", () => {
  it.effect("new/resumed sessions, dynamic tools, auto mode, plugins, compaction, review, rewind, rules, and HE-164 settings", () =>
    Effect.gen(function* () {
      const { spec, codex, boardTools } = yield* launch()
      eq([spec.program, spec.args], ["/opt/huntaway/bin/huntaway", ["codex-run", "/data/runs/r1/codex.json"]])
      assert.strictEqual(spec.prompt, '{"type":"user","uuid":"p1","message":{"role":"user","content":"Do it."}}\n')
      eq([spec.input, spec.promptId, spec.systemPrompt], [true, null, null])
      const env = new Map(spec.env)
      eq(
        [env.get("CODEX_HOME"), env.get("HUNTAWAY_CODEX_BIN"), env.get("TMPDIR"), env.get("HUNTAWAY_TASK_ID")],
        ["/home/me/.codex-work", "codex", "/tmp/ha/t1", "t1"],
      )
      assert.isFalse(env.has("CLAUDE_CODE_ENABLE_TODO_TOOLS") || env.has("CLAUDE_CODE_ENABLE_TASKS"))
      eq(
        [codex.approval_policy, codex.approvals_reviewer, codex.sandbox, codex.developer_instructions],
        ["untrusted", "user", "workspace-write", "You are an agent."],
      )
      eq(codex.writable_roots, ["/w/.git", "/home/me/.cache", "/tmp/ha/t1"])
      eq(
        [boardTools, codex.requests_on_output, codex.board_tools?.["type"], codex.board_tools?.["name"], spec.mcpRun?.in_process],
        [true, true, "namespace", "huntaway", false],
      )
      eq(Object.keys(spec.mcpServers ?? {}).toSorted(), ["gh", "huntaway"])

      const kept = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", session_id: "s1" }, sessionBoardTools: true })
      eq(
        [kept.codex.thread_id, kept.codex.board_tools, kept.codex.requests_on_output, kept.boardTools, kept.spec.mcpRun?.in_process],
        ["s1", null, true, false, true],
      )
      eq(Object.keys(kept.spec.mcpServers ?? {}), ["gh"])
      const old = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", session_id: "s0" }, sessionBoardTools: false, permissionMode: "auto" })
      eq([old.codex.board_tools, old.codex.requests_on_output, old.codex.review_waits], [null, true, true])
      assert.isDefined(old.spec.mcpServers?.["huntaway"])
      const auto = yield* launch({ permissionMode: "auto" })
      eq([auto.codex.approvals_reviewer, auto.codex.review_waits], ["auto_review", false])

      const pl = yield* launch({
        served: {
          gh: false,
          desktop: false,
          plugins: [
            { name: "notes", preApproved: true },
            { name: "asks", preApproved: false },
          ],
        },
      })
      eq([Object.keys(pl.spec.mcpServers ?? {}).toSorted(), pl.codex.approved_mcp_servers], [["asks", "huntaway", "notes"], ["notes"]])

      const cmp = yield* launch({ kind: "compact", prompt: "" })
      eq(
        [cmp.spec.input, cmp.spec.prompt, cmp.codex.compact, cmp.codex.requests_on_output, cmp.codex.board_tools, cmp.boardTools],
        [false, "", true, false, null, false],
      )

      const fs = { "/w": "read", "/w/target": "write" } as const
      const rev = yield* launch({ task: { id: TaskId.make("t1"), kind: "review", session_id: null }, reviewFilesystem: fs })
      eq([rev.codex.approval_policy, rev.codex.sandbox, rev.codex.filesystem], ["never", "read-only", fs])
      assert.isTrue(rev.codex.developer_instructions.endsWith(REVIEW_SANDBOX_NOTE))
      assert.include(rev.codex.disabled_mcp_tools["gh"] ?? [], "pr_merge")

      const rew = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", session_id: "s1" }, sessionBoardTools: true, revertBeforeTurn: "turn-3" })
      assert.strictEqual(rew.codex.revert_before_turn, "turn-3")

      const asks = yield* launch({ permissionMode: "bypassPermissions", rules: { rules: [{ tool: "Bash", decision: "ask" }], expiry_minutes: 30 } })
      eq([asks.codex.approval_policy, asks.codex.approvals_reviewer, asks.codex.sandbox], ["untrusted", "user", "workspace-write"])
      eq(asks.codex.approval_rules?.rules, [{ tool: "Bash", decision: "ask" }])
      assert.include(
        (yield* launch({ rules: { rules: [{ tool: "Bash", decision: "never" }], expiry_minutes: 30 } }).pipe(Effect.flip)).reason,
        "Codex can't be stopped from using",
      )
      assert.strictEqual((yield* launch({ exe: null }).pipe(Effect.flip))._tag, "LaunchRefused")

      const served = { gh: true, desktop: false, settings: true }
      const asst = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", task_type: "assistant", session_id: null }, served })
      assert.isDefined(asst.spec.mcpServers?.["settings"])
      assert.include(asst.codex.approved_mcp_servers, "settings")
      eq([asst.spec.mcpRun?.assistant, asst.spec.mcpRun?.settings], [true, true])

      const regular = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", task_type: null, session_id: null }, served })
      eq([regular.spec.mcpServers?.["settings"], regular.spec.mcpRun?.assistant, regular.spec.mcpRun?.settings], [undefined, undefined, undefined])
      assert.notInclude(regular.codex.approved_mcp_servers, "settings")
    }),
  )
})
