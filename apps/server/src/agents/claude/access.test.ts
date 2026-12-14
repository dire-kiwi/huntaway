import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { ghHook, hookSettings } from "../rules.ts"
import {
  approvesOwnWaits,
  boardToolsAllowed,
  cacheDirsIn,
  codexEffort,
  GH_READ_ONLY,
  ghAllowed,
  githubAccount,
  noRunTools,
  reviewFilesystem,
  usesServer,
} from "./access.ts"
import type { CodexModel } from "./access.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const TOOLS = ["list_tasks", "get_task", "get_task_field", "create_task", "wait"]
const REVIEW_TOOLS = ["get_task", "get_task_field", "wait", "submit_review"]
const acc = (github_account: string | null) => ({ github_account })
const env = (k: string) => ({ XDG_CACHE_HOME: "/h/xdg/cache", XDG_DATA_HOME: "/h/xdg/data", CARGO_HOME: "/h/cargo" })[k] ?? ""
const model = (id: string, is_default: boolean, efforts: ReadonlyArray<string>, default_effort: string | null): CodexModel => ({
  id,
  is_default,
  efforts,
  default_effort,
})
const args = (mode: "default" | "acceptEdits" | "plan" | "dontAsk" | "bypassPermissions" | "auto", review: boolean) => [
  "-p",
  "--permission-mode",
  mode,
  "--allowedTools",
  ...boardToolsAllowed(mode, review ? REVIEW_TOOLS : TOOLS),
  "mcp__gh__pr_view",
  "--disallowedTools",
  "mcp__gh__pr_merge",
  "--add-dir",
  "/a",
]
const old = (mode: string, allowed: string) => ["-p", "--permission-mode", mode, "--allowedTools", allowed, "mcp__gh__pr_view", "--add-dir", "/a"]

describe("access", () => {
  it("caches, reviewer filesystem, ghAllowed, codexEffort, and githubAccount", () => {
    eq(
      cacheDirsIn("/h", () => null),
      ["/h/.cache", "/h/.npm", "/h/.cargo/registry", "/h/.cargo/git", "/h/.local/share/pnpm"],
    )
    eq(cacheDirsIn("/h", env), ["/h/xdg/cache", "/h/.npm", "/h/cargo/registry", "/h/cargo/git", "/h/xdg/data/pnpm"])

    const fs = reviewFilesystem(["/home/me/.cache", "/home/me/.cache/w/target"], ["/home/me/.cache/w", "/home/me/.cache/repo/.git"])
    eq(Object.entries(fs), [
      ["/home/me/.cache", "write"],
      ["/home/me/.cache/repo/.git", "read"],
      ["/home/me/.cache/w", "read"],
      ["/home/me/.cache/w/target", "write"],
    ])

    eq(ghAllowed({ merging: false, kind: "task" }), GH_READ_ONLY)
    eq(ghAllowed({ merging: true, kind: "task" }), [...GH_READ_ONLY, "pr_merge"])
    assert.isFalse(ghAllowed({ merging: true, kind: "review" }).includes("pr_merge"))

    const models = [
      model("gpt-5.5", true, ["low", "medium", "high", "xhigh"], "medium"),
      model("gpt-6", false, ["low", "max"], null),
      model("odd", false, [], null),
    ]
    const efforts: ReadonlyArray<readonly [string | null, string | null, string | null]> = [
      ["max", "gpt-5.5", "medium"],
      ["high", "gpt-5.5", "high"],
      ["max", null, "medium"],
      ["max", "gpt-6", "max"],
      ["high", "gpt-6", null],
      ["max", "gpt-7", "max"],
      ["max", "odd", "max"],
      [null, "gpt-5.5", null],
    ]
    for (const [effort, m, want] of efforts) assert.strictEqual(codexEffort(effort, m, models), want)
    eq(
      [
        githubAccount(acc(null), acc(null)),
        githubAccount(acc(null), acc("me")),
        githubAccount(null, acc("me")),
        githubAccount(acc("work-me"), acc("me")),
        githubAccount(acc(" "), acc("me")),
      ],
      [null, "me", "me", "work-me", "me"],
    )
  })

  it.effect("gh hook, usesServer, and auto-mode wait approvals", () =>
    Effect.gen(function* () {
      assert.strictEqual(
        yield* hookSettings([ghHook("/opt/it's here/huntaway")]),
        `{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"'/opt/it'\\\\''s here/huntaway' gh-hook","timeout":10}]}]}}`,
      )
      eq(
        [
          usesServer(noRunTools, "gh", true),
          usesServer({ ...noRunTools, disallowed: ["mcp__gh"] }, "gh", true),
          usesServer({ ...noRunTools, mcp_servers: { gh: {} } }, "gh", true),
          usesServer(noRunTools, "gh", false),
        ],
        [true, false, false, false],
      )
      for (const mode of ["default", "acceptEdits", "plan", "dontAsk", "bypassPermissions"] as const) {
        eq(boardToolsAllowed(mode, TOOLS), ["mcp__huntaway"])
        eq([approvesOwnWaits(args(mode, false)), approvesOwnWaits(old(mode, "mcp__huntaway__get_task"))], [false, false], mode)
      }
      for (const review of [false, true]) {
        const auto = boardToolsAllowed("auto", review ? REVIEW_TOOLS : TOOLS)
        assert.isTrue(auto.includes("mcp__huntaway__get_task") && auto.includes("mcp__huntaway__get_task_field"))
        assert.isFalse(auto.some((t) => t === "mcp__huntaway__wait" || t === "mcp__huntaway"))
        eq([auto.includes("mcp__huntaway__submit_review"), approvesOwnWaits(args("auto", review))], [review, true])
      }
      for (const mode of ["auto", "default", "dontAsk", "plan"]) {
        for (const allowed of ["mcp__huntaway", "mcp__issue_agent", "mcp__issue_agent__wait", "mcp__gh__pr_list,mcp__issue_agent"]) {
          assert.isFalse(approvesOwnWaits(old(mode, allowed)), `${mode} ${allowed}`)
        }
      }
      eq(
        [approvesOwnWaits(old("auto", "mcp__huntaway__get_task")), approvesOwnWaits(["codex-run", "/runs/r/codex.json"]), approvesOwnWaits([])],
        [true, false, false],
      )
    }),
  )
})
