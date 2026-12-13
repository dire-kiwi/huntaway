import { assert, describe, it } from "@effect/vitest"
import { mcpServerConfig } from "./servers.ts"
import { defaultSpec, isClaudeModel, policy, REVIEW_PROFILE, specFromJson, threadParams } from "./spec.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const spec = (sandbox: string, fs: Record<string, string>) => defaultSpec({ sandbox, approval_policy: "never", writable_roots: ["/repo/.git"], filesystem: fs })
const config = (x: Record<string, unknown>): Record<string, unknown> => {
  const c = x["config"]
  return typeof c === "object" && c !== null ? { ...c } : {}
}

describe("Codex's spec", () => {
  it("maps permission modes, reviewer filesystem, MCP servers, Claude models, and specFromJson", () => {
    const modes: ReadonlyArray<readonly [string, boolean, readonly [string, string, string]]> = [
      ["default", false, ["untrusted", "user", "workspace-write"]],
      ["bypassPermissions", true, ["never", "user", "danger-full-access"]],
      ["acceptEdits", true, ["never", "user", "read-only"]],
      ["auto", false, ["on-request", "auto_review", "workspace-write"]],
      ["dontAsk", false, ["never", "user", "workspace-write"]],
      ["acceptEdits", false, ["on-request", "user", "workspace-write"]],
    ]
    for (const [mode, review, want] of modes) eq(policy(mode, review), want)
    assert.strictEqual(policy("plan", false)[2], "read-only")
    eq([isClaudeModel("opus"), isClaudeModel("claude-sonnet-5-5"), isClaudeModel("gpt-6.1-sol")], [true, true, false])

    let p = threadParams(spec("read-only", { "/w": "read", "/w/target": "write", "/home/me/.npm": "write" }), "/w", {})
    eq([p["sandbox"], config(p)["sandbox_workspace_write"], config(p)["default_permissions"]], [undefined, undefined, REVIEW_PROFILE])
    const revFs = { ":tmpdir": "write", ":slash_tmp": "write", "/w": "read", "/w/target": "write", "/home/me/.npm": "write" }
    eq(config(p)["permissions"], { [REVIEW_PROFILE]: { extends: ":read-only", filesystem: revFs, network: { enabled: true } } })
    p = threadParams(spec("read-only", {}), "/w", {})
    eq([p["sandbox"], config(p)["permissions"]], ["read-only", undefined])
    p = threadParams(spec("workspace-write", { "/w/target": "write" }), "/w", {})
    eq(
      [p["sandbox"], config(p)["sandbox_workspace_write"], config(p)["default_permissions"]],
      ["workspace-write", { network_access: true, writable_roots: ["/repo/.git"] }, undefined],
    )

    const stdio = { type: "stdio", command: "x", args: ["mcp"], env: { A: "1" } }
    const http = { type: "http", url: "https://h/mcp", headers: { Authorization: "Bearer t" } }
    eq(mcpServerConfig("s", stdio, false, [], false), { command: "x", args: ["mcp"], env: { A: "1" } })
    eq(mcpServerConfig("h", http, false, [], false), { url: "https://h/mcp", http_headers: { Authorization: "Bearer t" } })
    eq(
      [
        mcpServerConfig("s", stdio, true, [], false)?.["default_tools_approval_mode"],
        mcpServerConfig("e", { type: "sse", url: "u" }, false, [], false),
        mcpServerConfig("huntaway", { command: "ia" }, false, [], false)?.["tool_timeout_sec"],
        mcpServerConfig("images", { command: "ia" }, true, [], false)?.["tool_timeout_sec"],
        mcpServerConfig("s", stdio, false, ["w"], false)?.["disabled_tools"],
      ],
      ["approve", null, 3900, 900, ["w"]],
    )
    const board = mcpServerConfig("huntaway", { command: "ia" }, false, [], true)
    eq([board?.["default_tools_approval_mode"], board?.["tools"]], ["approve", { wait: { approval_mode: "prompt" } }])
    eq(
      [mcpServerConfig("huntaway", { command: "ia" }, false, [], false)?.["tools"], mcpServerConfig("s", stdio, true, [], true)?.["tools"]],
      [undefined, undefined],
    )
    const desktop = mcpServerConfig("desktop", http, false, ["act"], false)
    const tools = desktop?.["tools"]
    const tool = (name: string) => (typeof tools === "object" && tools !== null ? Reflect.get(tools, name) : undefined)
    eq(
      [desktop?.["default_tools_approval_mode"], tool("read"), tool("act"), desktop?.["disabled_tools"]],
      [undefined, { approval_mode: "approve" }, undefined, ["act"]],
    )

    const base = { cwd: "/w", approval_policy: "never", approvals_reviewer: "user", sandbox: "read-only" }
    eq([specFromJson(base), specFromJson({ ...base, cwd: 1 }), specFromJson([])], [defaultSpec(base), null, null])
    const read = specFromJson({
      ...base,
      plan: true,
      writable_roots: ["/a", 2],
      board_tools: { type: "namespace", name: "huntaway", tools: [] },
      revert_before_turn: "t1",
      config_overrides: ["a=b"],
      approval_rules: { rules: [{ tool: "Bash", decision: "ask" }] },
    })
    eq([read?.plan, read?.writable_roots, read?.revert_before_turn, read?.config_overrides], [true, [], "t1", ["a=b"]])
    eq(
      [read?.board_tools, read?.approval_rules],
      [
        { type: "namespace", name: "huntaway", tools: [] },
        { rules: [{ tool: "Bash", decision: "ask" }], expiry_minutes: 30 },
      ],
    )
    eq(
      [
        specFromJson({ ...base, board_tools: { type: "function" } })?.board_tools,
        specFromJson({ ...base, approval_rules: { rules: [{ tool: "Bash", decision: "maybe" }] } }),
      ],
      [null, null],
    )
  })
})
