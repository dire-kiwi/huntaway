import { assert, describe, it } from "@effect/vitest"
import { TaskId } from "@huntaway/contracts"
import { Effect } from "effect"
import {
  BROWSER_TOOLS,
  DESKTOP_READS,
  GH_READ_ONLY,
  GH_WRITES,
  noRunTools,
  SETTINGS_SERVER,
  SETTINGS_TOOLS,
  SPACES_ASKS_ITSELF,
  SPACES_READS,
} from "../claude/access.ts"
import { acpLaunch, acpServers } from "./launch.ts"
import type { AcpLaunchInput } from "./launch.ts"
import { isApprovedMcp } from "./spec.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const bearer = [{ name: "Authorization", value: "Bearer s" }]
const httpSrv = (name: string, url: string, headers = bearer) => ({ type: "http" as const, name, url, headers })
const launch = (fields: Partial<AcpLaunchInput> = {}) =>
  acpLaunch({
    run: "r1",
    runDir: "/data/runs/r1",
    kind: "prompt",
    task: { id: TaskId.make("t1"), kind: "task", session_id: null },
    cwd: "/w",
    exe: "/opt/huntaway/bin/huntaway",
    home: "/home/me",
    configDir: "~/.gemini-work",
    command: null,
    tmp: "/tmp/ha/t1",
    model: "gemini-3-pro",
    effort: "high",
    permissionMode: "acceptEdits",
    tools: noRunTools,
    served: { gh: true, desktop: false },
    githubAccount: "me",
    systemPrompt: "You are an agent.",
    prompt: "Do it.",
    promptId: "p1",
    mcp: {
      url: "http://127.0.0.1:1/api/mcp/r1/",
      secret: "s",
      manifest: { initializeResult: { instructions: "The board." }, toolsListResult: { tools: [{ name: "get_task" }] } },
    },
    ...fields,
  })

describe("an ACP agent's run's launch", () => {
  it.effect("runs the adapter on acp.json, handles command/session/configDir, and refuses missing exe or compaction", () =>
    Effect.gen(function* () {
      const { spec, acp } = yield* launch()
      eq(acp, {
        cwd: "/w",
        program: "agy",
        args: ["acp"],
        session_id: null,
        model: "gemini-3-pro",
        effort: "high",
        mode: "acceptEdits",
        system_prompt: "You are an agent.",
        input: true,
        requests_on_output: true,
        mcp_servers: [httpSrv("huntaway", "http://127.0.0.1:1/api/mcp/r1/huntaway"), httpSrv("gh", "http://127.0.0.1:1/api/mcp/r1/gh")],
        approved_mcp: { gh: [...GH_READ_ONLY, ...GH_WRITES] },
      })
      eq(
        { ...spec, mcpServers: Object.keys(spec.mcpServers ?? {}) },
        {
          program: "/opt/huntaway/bin/huntaway",
          args: ["acp-run", "/data/runs/r1/acp.json"],
          env: [
            ["TMPDIR", "/tmp/ha/t1"],
            ["HUNTAWAY_TASK_ID", "t1"],
            ["GEMINI_HOME", "/home/me/.gemini-work"],
          ],
          cwd: "/w",
          configDir: "~/.gemini-work",
          prompt: '{"type":"user","uuid":"p1","message":{"role":"user","content":"Do it."}}\n',
          input: true,
          promptId: null,
          systemPrompt: null,
          mcpServers: ["huntaway", "gh"],
          mcpRun: { cwd: "/w", github_account: "me", review: false, in_process: false, desktop: false },
          acp,
        },
      )

      const custom = yield* launch({
        command: " my-agent  --acp --verbose ",
        configDir: null,
        task: { id: TaskId.make("t1"), kind: "review", session_id: "sess-1" },
        model: null,
      })
      eq([custom.acp.program, custom.acp.args, custom.acp.session_id, custom.acp.model], ["my-agent", ["--acp", "--verbose"], "sess-1", null])
      eq(
        [custom.spec.env.some(([k]) => k === "GEMINI_HOME"), custom.spec.mcpRun?.review, (yield* launch({ configDir: " " })).spec.env.length],
        [false, true, 2],
      )
      assert.include((yield* Effect.flip(launch({ exe: null }))).reason, "launcher")
      assert.include((yield* Effect.flip(launch({ kind: "compact" }))).reason, "can't be compacted")
    }),
  )

  it.effect("merges MCP servers, pre-approves tools, enforces review/plan/custom gh (HE-155) and assistant settings (HE-164)", () =>
    Effect.gen(function* () {
      const tools = {
        ...noRunTools,
        mcp_servers: {
          gh: { command: "my-gh", args: ["serve"], env: { TOKEN: "t" } },
          huntaway: { type: "http", url: "http://elsewhere" },
          sentry: { type: "streamable-http", url: "https://mcp.sentry.dev", headers: { Authorization: "k" } },
          old: { type: "sse", url: "http://sse" },
          odd: { type: "stdio" },
        },
      }
      const merged = yield* launch({ tools, served: { gh: true, desktop: false, plugins: [{ name: "docs", preApproved: true }] } })
      eq(merged.acp.mcp_servers, [
        httpSrv("huntaway", "http://127.0.0.1:1/api/mcp/r1/huntaway"),
        httpSrv("docs", "http://127.0.0.1:1/api/mcp/r1/docs"),
        { name: "gh", command: "my-gh", args: ["serve"], env: [{ name: "TOKEN", value: "t" }] },
        httpSrv("sentry", "https://mcp.sentry.dev", [{ name: "Authorization", value: "k" }]),
      ])
      eq(acpServers({ a: { command: "x" }, b: null, c: { type: "http" }, d: "no" }), [{ name: "a", command: "x", args: [], env: [] }])

      const { acp } = yield* launch({
        served: {
          gh: true,
          desktop: true,
          spaces: true,
          browser: true,
          plugins: [
            { name: "docs", preApproved: true, tools: ["list_documents", "get_document"] },
            { name: "custom", preApproved: false, tools: ["anything"] },
          ],
        },
        tools: {
          ...noRunTools,
          mcp_servers: { sentry: { type: "http", url: "https://mcp.sentry.dev" }, linear: { type: "http", url: "https://mcp.linear.app" } },
          allowed: ["mcp__sentry", "mcp__linear__get_issue"],
        },
      })
      eq(acp.approved_mcp, {
        browser: BROWSER_TOOLS,
        docs: ["list_documents", "get_document"],
        gh: [...GH_READ_ONLY, ...GH_WRITES],
        desktop: DESKTOP_READS,
        spaces: [...SPACES_READS, ...SPACES_ASKS_ITSELF],
        sentry: "all",
        linear: ["get_issue"],
      })
      const okTools = ["browser:navigate", "docs:list_documents", "gh:pr_view", "gh:pr_create", "linear:get_issue"]
      const noTools = [
        "huntaway:spoofed_tool",
        "browser:use_navigate",
        "docs:admin_delete",
        "gh:enterprise_delete",
        "desktop:act",
        "custom:anything",
        "linear:create_issue",
      ]
      for (const pair of okTools) assert.isTrue(isApprovedMcp(acp.approved_mcp, pair.split(":")[0] ?? "", pair.split(":")[1] ?? ""), pair)
      for (const pair of noTools) assert.isFalse(isApprovedMcp(acp.approved_mcp, pair.split(":")[0] ?? "", pair.split(":")[1] ?? ""), pair)

      eq((yield* launch({ task: { id: TaskId.make("t1"), kind: "review", session_id: null }, permissionMode: "auto" })).acp.approved_mcp, { gh: GH_READ_ONLY })
      eq((yield* launch({ permissionMode: "plan" })).acp.approved_mcp, { gh: GH_READ_ONLY })
      eq((yield* launch({ tools: { ...noRunTools, mcp_servers: { gh: { command: "my-gh" } } } })).acp.approved_mcp, {})

      const served = { gh: true, desktop: false, settings: true }
      const asst = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", task_type: "assistant", session_id: null }, served })
      assert.isDefined(asst.spec.mcpServers?.[SETTINGS_SERVER])
      eq([asst.acp.mcp_servers.some((s) => s.name === SETTINGS_SERVER), asst.acp.approved_mcp?.[SETTINGS_SERVER]], [true, SETTINGS_TOOLS])
      eq([asst.spec.mcpRun?.assistant, asst.spec.mcpRun?.settings], [true, true])

      const regular = yield* launch({ task: { id: TaskId.make("t1"), kind: "task", task_type: null, session_id: null }, served })
      eq([regular.spec.mcpServers?.[SETTINGS_SERVER], regular.acp.mcp_servers.some((s) => s.name === SETTINGS_SERVER)], [undefined, false])
      eq([regular.acp.approved_mcp?.[SETTINGS_SERVER], regular.spec.mcpRun?.settings], [undefined, undefined])
    }),
  )
})
