import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { INSTRUCTIONS } from "../../mcp/McpServers.ts"
import { boardTools, classify, codexResponse, fitted, NAMESPACE_DESCRIPTION_MAX, promptAnswer, requestId, toolAnswer } from "./requests.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const elicit = (tool: string, params: unknown) => ({
  id: 1,
  method: "mcpServer/elicitation/request",
  params: {
    threadId: "main",
    serverName: "huntaway",
    mode: "form",
    message: `Allow the huntaway MCP server to run tool "${tool}"?`,
    requestedSchema: { type: "object", properties: {} },
    _meta: { tool_params: params },
  },
})
const acp = (params: unknown) => classify({ id: 7, method: "acp/requestPermission", params })
const acpTool = (kind: string) => {
  const c = acp({ itemId: "x", tool: kind, title: "t", input: {} })
  return c._tag === "Prompt" ? c.tool_name : c._tag
}
const acpCall = (server: string, serverTool: string, named?: boolean) =>
  acp({ itemId: "b", tool: `mcp__${server}__${serverTool}`, title: "t", input: {}, server, server_tool: serverTool, server_named: named })
const acpIn = (tool: string, title: string, input: unknown) => {
  const c = acp({ itemId: "c", tool, title, input })
  return c._tag === "Prompt" ? c.input : null
}

describe("Codex's requests", () => {
  it("classifies approvals, elicitations, tool calls, unsupported methods, and ACP permissions", () => {
    const cmdReq = {
      id: 0,
      method: "item/commandExecution/requestApproval",
      params: { itemId: "c1", command: "/usr/bin/bash -lc 'make'", cwd: "/w", reason: "Build" },
    }
    eq(classify(cmdReq), {
      _tag: "Prompt",
      tool_name: "Bash",
      input: { command: "make", cwd: "/w", description: "Build" },
      tool_use_id: "c1",
      ask: { id: 0, method: "item/commandExecution/requestApproval" },
    })
    const chg = classify({
      id: 1,
      method: "item/fileChange/requestApproval",
      params: { itemId: "f1" },
      item: { type: "fileChange", id: "f1", changes: [{ path: "/w/a", kind: { type: "add" }, diff: "x" }] },
    })
    eq(chg._tag === "Prompt" ? [chg.tool_name, chg.input] : null, ["ApplyPatch", { changes: [{ path: "/w/a", kind: "add", move_path: null, diff: "x" }] }])

    const wait = classify(elicit("wait", { reason: "waiting for CI", command: " gh pr checks 1 " }))
    eq(wait._tag === "Prompt" ? [wait.tool_name, wait.input] : null, ["Bash", { command: "gh pr checks 1", description: "Run while waiting: waiting for CI" }])
    const accept = { _tag: "Answer", answer: { result: { action: "accept", content: {} } } }
    eq([classify(elicit("wait", { seconds: 60, command: "" })), classify(elicit("get_task", { task: "IA-1" }))], [accept, accept])
    const bare = classify(elicit("wait", null))
    is(bare._tag === "Prompt" ? bare.tool_name : null, "mcp__huntaway__wait")

    eq(classify({ id: 2, method: "item/tool/call", params: { namespace: "huntaway", tool: "get_task", arguments: { task: "A-1" } } }), {
      _tag: "Tool",
      tool: "get_task",
      args: { task: "A-1" },
    })
    is(classify({ id: 2, method: "item/tool/call", params: { namespace: "issue_agent", tool: "get_task" } })._tag, "Tool")
    const unsup = { _tag: "Answer", answer: { error: { code: -32601, message: "Method not supported by Huntaway: account/chatgptAuthTokens/refresh" } } }
    eq(classify({ id: 3, method: "account/chatgptAuthTokens/refresh", params: {} }), unsup)

    const readReq = acp({ itemId: "tc1", tool: "read", title: "Read src/a.ts", input: { path: "src/a.ts" } })
    eq(readReq, {
      _tag: "Prompt",
      tool_name: "Read",
      input: { path: "src/a.ts", description: "Read src/a.ts" },
      tool_use_id: "tc1",
      ask: { id: 7, method: "acp/requestPermission" },
    })
    const kindMap: ReadonlyArray<readonly [string, string]> = [
      ["read", "Read"],
      ["edit", "Edit"],
      ["delete", "Edit"],
      ["move", "Edit"],
      ["search", "Grep"],
      ["fetch", "WebFetch"],
      ["execute", "Bash"],
      ["think", "Think"],
      ["switch_mode", "switch_mode"],
      ["other", "other"],
      ["", "tool"],
      ["mcp__acp__read", "Read"],
      ["mcp__acp__fetch", "WebFetch"],
      ["mcp__acp__Open the docs", "mcp__acp__Open the docs"],
      ["mcp__gh__pr_view", "mcp__gh__pr_view"],
    ]
    for (const [kind, want] of kindMap) is(acpTool(kind), want, kind)

    eq(acpCall("huntaway", "list_projects", true), { _tag: "Answer", answer: { result: { decision: "accept" } } })
    const prompts = [
      acpCall("huntaway", "delete_task", false),
      acpCall("huntaway", "delete_task"),
      acpCall("huntaway__x", "run", true),
      acpCall("huntaway", "x__run", true),
      acpCall("huntaway", "run", true),
      acp({ itemId: "b", tool: "mcp__huntaway__list_projects", title: "t", input: {}, server_named: true }),
    ]
    for (const c of prompts) is(c._tag, "Prompt")
    eq(acpIn("execute", "ls -la", null), { command: "ls -la", description: "ls -la" })
    eq(acpIn("fetch", "Fetch", "https://x"), { input: "https://x", description: "Fetch" })
    eq(acpIn("execute", "make", { command: "make", description: "Build" }), { command: "make", description: "Build" })
  })

  it.effect("encodes answers, lines, ids, and boardTools namespace", () =>
    Effect.gen(function* () {
      const allow = { behavior: "allow", updatedInput: { answers: { q: { answers: ["a"] } } } } as const
      const deny = { behavior: "deny" } as const
      const cases: ReadonlyArray<readonly [Parameters<typeof promptAnswer>[0], Parameters<typeof promptAnswer>[1], unknown]> = [
        [{ id: 1, method: "item/commandExecution/requestApproval" }, allow, { decision: "accept" }],
        [{ id: 1, method: "item/fileChange/requestApproval" }, deny, { decision: "decline" }],
        [{ id: 1, method: "item/permissions/requestApproval", permissions: { x: 1 } }, deny, { permissions: {}, scope: "turn" }],
        [{ id: 1, method: "item/permissions/requestApproval", permissions: { x: 1 } }, allow, { permissions: { x: 1 }, scope: "turn" }],
        [{ id: 1, method: "mcpServer/elicitation/request" }, allow, { action: "accept", content: {} }],
        [{ id: 1, method: "item/tool/requestUserInput" }, allow, { answers: { q: { answers: ["a"] } } }],
        [{ id: 1, method: "item/tool/requestUserInput" }, deny, { answers: {} }],
        [{ id: 7, method: "acp/requestPermission" }, { behavior: "allow" }, { decision: "accept" }],
        [{ id: 7, method: "acp/requestPermission" }, deny, { decision: "decline" }],
      ]
      for (const [ask, resp, want] of cases) eq(promptAnswer(ask, resp), want)
      eq(toolAnswer({ content: [{ type: "text", text: '{\n  "a": 1\n}' }] }), { contentItems: [{ type: "inputText", text: '{\n  "a": 1\n}' }], success: true })
      eq(toolAnswer({ content: [{ type: "text", text: "Error: boom" }], isError: true }), {
        contentItems: [{ type: "inputText", text: "Error: boom" }],
        success: false,
      })

      is(yield* codexResponse(7, { result: { decision: "accept" } }), '{"type":"codex_response","id":7,"result":{"decision":"accept"}}')
      eq([yield* requestId(7), yield* requestId("a")], ["codex:7", 'codex:"a"'])

      const nsDesc = boardTools({ initializeResult: { instructions: INSTRUCTIONS }, toolsListResult: { tools: [] } })
      const desc = typeof nsDesc["description"] === "string" ? nsDesc["description"] : ""
      assert.isTrue(INSTRUCTIONS.length > NAMESPACE_DESCRIPTION_MAX && desc.length <= NAMESPACE_DESCRIPTION_MAX, String(desc.length))
      assert.isTrue(INSTRUCTIONS.startsWith(desc) && desc.endsWith("."), desc)
      eq([fitted("Short.", 1024), fitted("One two three.", 5)], ["Short.", "One t"])

      const ns = boardTools({
        initializeResult: { instructions: "The board." },
        toolsListResult: {
          tools: [
            { name: "get_task", description: "Get it.", inputSchema: { type: "object", properties: {} } },
            { name: "permission_prompt" },
            { name: "wait" },
          ],
        },
      })
      eq(ns, {
        type: "namespace",
        name: "huntaway",
        description: "The board.",
        tools: [
          { type: "function", name: "get_task", description: "Get it.", inputSchema: { type: "object", properties: {} } },
          { type: "function", name: "wait", description: "", inputSchema: { type: "object" } },
        ],
      })
    }),
  )
})
