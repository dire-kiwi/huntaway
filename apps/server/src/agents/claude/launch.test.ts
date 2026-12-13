import { assert, describe, it } from "@effect/vitest"
import { TaskId } from "@huntaway/contracts"
import type { PermissionMode } from "@huntaway/contracts"
import type { Rules } from "@huntaway/shared"
import { Effect, Schema } from "effect"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM } from "../../prompts/settingsAgent.ts"
import { defaultRuleSet } from "../rules.ts"
import { noRunTools, SETTINGS_SERVER, toolPrefix } from "./access.ts"
import { launchGoldens } from "./fixtures/launchSpecs.ts"
import type { LaunchGolden } from "./fixtures/launchSpecs.ts"
import { claudeLaunch, initializeLine, recordedEffort } from "./launch.ts"
import type { ClaudeLaunchInput } from "./launch.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)

const cases: Readonly<Record<string, Partial<ClaudeLaunchInput>>> = {
  "a task's first run": {},
  "a resumed session with a model and effort": { effort: "ultra" },
  "auto mode": { permissionMode: "auto" },
  "bypass without rules": { permissionMode: "bypassPermissions" },
  "plan mode with minimal effort": { permissionMode: "plan", effort: "minimal" },
  "a merging task": {},
  "a compaction": { kind: "compact" },
  "a labelled task": { addDirs: ["/data/documents/TASK"] },
  "a review thread": {},
  "a scratch task": {},
  "a config with its own folder and a proxy": {
    configDir: "~/.claude-work",
    apiEnv: [
      ["ANTHROPIC_BASE_URL", "https://proxy.example/v1"],
      ["ANTHROPIC_AUTH_TOKEN", "k-123"],
      ["ANTHROPIC_API_KEY", ""],
    ],
  },
  "the assistant, with the default approval rules": { rules: defaultRuleSet() },
  "the assistant in bypass, with rules that ask and refuse": {
    permissionMode: "bypassPermissions",
    rules: {
      rules: [
        { tool: "Bash", decision: "ask" },
        { tool: "WebFetch", decision: "never" },
        { tool: "mcp__github__*", decision: "ask" },
        { tool: "mcp__huntaway__create_task", decision: "ask" },
      ],
      expiry_minutes: 30,
    } satisfies Rules,
  },
}

const flag = (args: ReadonlyArray<string>, name: string) => args[args.indexOf(name) + 1] ?? ""
const settingsOf = (args: ReadonlyArray<string>) => Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(flag(args, "--settings")).pipe(Effect.orDie)
const agentsOf = (args: ReadonlyArray<string>) =>
  Schema.decodeEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Record(Schema.String, Schema.Unknown))))(flag(args, "--agents")).pipe(
    Effect.orDie,
  )
const asks = (spec: { readonly args: ReadonlyArray<string> }) => Effect.map(settingsOf(spec.args), (s) => typeof s === "object" && s !== null && "env" in s)

const BASE_LAUNCH: Omit<ClaudeLaunchInput, "task" | "cwd" | "prompt" | "mcp"> = {
  run: "RUN",
  runDir: "/data/runs/RUN",
  kind: "prompt",
  program: "claude",
  exe: "/opt/huntaway/bin/huntaway",
  home: "/home/me",
  configDir: null,
  apiEnv: [],
  telemetryEnv: [],
  tmp: "/tmp/ha-0/TASKTMP",
  resumeAt: null,
  model: "opus",
  effort: "high",
  permissionMode: "default" satisfies PermissionMode,
  rules: null,
  tools: noRunTools,
  served: { gh: true, desktop: false, plugins: [{ name: "docs", preApproved: true }] },
  githubAccount: null,
  addDirs: [],
  attachmentDirs: [],
  promptId: "PROMPT",
  systemPrompt: "",
}
const inputOf = (golden: LaunchGolden, own: Partial<ClaudeLaunchInput> = {}): ClaudeLaunchInput => ({
  ...BASE_LAUNCH,
  task: { id: TaskId.make("TASK"), ...golden.task },
  cwd: golden.expected.cwd,
  prompt: golden.promptText,
  mcp: { url: "/api/mcp/RUN/", secret: "SECRET", manifest: golden.manifest },
  ...own,
})

const goldenOf = (name: string): LaunchGolden => launchGoldens[name] ?? assert.fail(`no golden ${name}`)
const first = (own: Partial<ClaudeLaunchInput> = {}) => inputOf(goldenOf("a task's first run"), own)
const chromeFlag = (name: string, own: Partial<ClaudeLaunchInput>) =>
  Effect.map(claudeLaunch(inputOf(goldenOf(name), { ...cases[name], ...own })), (spec) => spec.args.includes("--chrome"))
const taskOf = (over: Partial<ClaudeLaunchInput["task"]> = {}): ClaudeLaunchInput["task"] => ({
  id: TaskId.make("TASK"),
  kind: "task",
  task_type: null,
  merging: false,
  session_id: null,
  ...over,
})

describe("claudeLaunch", () => {
  it("covers every recorded case and maps recordedEffort", () => {
    eq(Object.keys(cases).toSorted(), Object.keys(launchGoldens).toSorted())
    eq([recordedEffort("minimal"), recordedEffort("ultra"), recordedEffort("high"), recordedEffort(null)], ["low", "max", "high", ""])
  })

  for (const [name, golden] of Object.entries(launchGoldens)) {
    it.effect(`launches as the old server did: ${name}`, () =>
      Effect.gen(function* () {
        const spec = yield* claudeLaunch(inputOf(golden, cases[name] ?? {}))
        const want = golden.expected
        eq([spec.program, spec.args], [want.program, want.args])
        eq(Object.fromEntries(spec.env.toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))), want.env)
        eq({ args: spec.args, config_dir: spec.configDir, cwd: spec.cwd }, want.spec)
        eq([spec.prompt, spec.promptId, spec.input], [want.prompt, want.awaited, want.input])
        eq([{ mcpServers: spec.mcpServers }, spec.mcpRun], [want.mcp, want.mcpRun])
      }),
    )
  }

  it.effect("no launcher, outputStyle (HE-102), plugins (HE-34), and initializeLine", () =>
    Effect.gen(function* () {
      const bare = yield* claudeLaunch(first({ exe: null, served: { gh: false, desktop: false } }))
      eq(
        [bare.args.includes("--settings"), bare.args.includes("mcp__docs"), bare.args.includes("mcp__gh__pr_view"), Object.keys(bare.mcpServers ?? {})],
        [false, false, true, []],
      )

      const withHooks = yield* settingsOf((yield* claudeLaunch(first({ outputStyle: "Explanatory" }))).args)
      assert.deepInclude(withHooks, { outputStyle: "Explanatory" })
      assert.property(withHooks, "hooks")
      eq(yield* settingsOf((yield* claudeLaunch(first({ exe: null, outputStyle: "Learning" }))).args), { outputStyle: "Learning" })

      const plugins = [
        { name: "notes", preApproved: true },
        { name: "asks", preApproved: false },
        { name: "off", preApproved: true },
      ]
      const pl = yield* claudeLaunch(first({ tools: { ...noRunTools, disallowed: ["mcp__off"] }, served: { gh: false, desktop: false, plugins } }))
      const hdr = { Authorization: "Bearer SECRET" }
      eq(pl.mcpServers, { notes: { type: "http", url: "/api/mcp/RUN/notes", headers: hdr }, asks: { type: "http", url: "/api/mcp/RUN/asks", headers: hdr } })
      eq([pl.args.includes("mcp__notes"), pl.args.includes("mcp__asks")], [true, false])

      const line = yield* initializeLine("r1", { initializeResult: { protocolVersion: "2025-11-25" }, toolsListResult: { tools: [] } })
      assert.strictEqual(
        line,
        '{"type":"control_request","request_id":"huntaway-init-r1","request":{"subtype":"initialize","sdkMcpServers":["huntaway"],"sdkMcpServerConfigs":{"huntaway":{"timeout":86400000,"disableAutoBackground":true}},"sdkMcpServerManifests":{"huntaway":{"initializeResult":{"protocolVersion":"2025-11-25"},"toolsListResult":{"tools":[]}}}}}',
      )
    }),
  )

  it.effect("learning builder subagent (HE-134), Code Mode (HE-107), and Chrome (HE-145)", () =>
    Effect.gen(function* () {
      const spec = yield* claudeLaunch(first({ model: "sonnet", builder: { model: "claude-opus-5-5", inProject: true } }))
      assert.strictEqual(flag(spec.args, "--model"), "sonnet")
      const agents = yield* agentsOf(spec.args)
      eq(Object.keys(agents), ["learning-builder"])
      const b = agents["learning-builder"] ?? {}
      const disallowed = ["quiz_ask", "quiz_hint", "quiz_mark", "learning_finish", "guide_answer", "request_user_input"].map((t) => `mcp__huntaway__${t}`)
      eq([b["model"], b["skills"], b["disallowedTools"]], ["claude-opus-5-5", ["learning-guide", "learning-quiz"], disallowed])
      assert.isTrue(typeof b["description"] === "string" && typeof b["prompt"] === "string")
      eq([(yield* claudeLaunch(first())).args.includes("--agents"), (yield* claudeLaunch(first({ builder: null }))).args.includes("--agents")], [false, false])

      const env = { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" } }
      const hooked = yield* settingsOf((yield* claudeLaunch(first({ codeMode: true }))).args)
      assert.deepInclude(hooked, env)
      assert.property(hooked, "hooks")
      eq(yield* settingsOf((yield* claudeLaunch(first({ exe: null, codeMode: true }))).args), env)
      const off = yield* claudeLaunch(first({ codeMode: false }))
      assert.notProperty(yield* settingsOf(off.args), "env")
      assert.isFalse(off.env.some(([k]) => k === "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"))

      const resumed = (own: Partial<ClaudeLaunchInput>) => {
        const input = first(own)
        return claudeLaunch({ ...input, task: { ...input.task, session_id: "s1" } })
      }
      const kept = yield* resumed({ codeMode: false, sessionCodeMode: true })
      eq([kept.args.includes("--resume"), yield* asks(kept)], [true, true])
      eq(
        [
          yield* asks(yield* resumed({ codeMode: true, sessionCodeMode: false })),
          yield* asks(yield* claudeLaunch(first({ codeMode: false, sessionCodeMode: true }))),
        ],
        [false, false],
      )

      const chromeOff = { ...noRunTools, disallowed: [toolPrefix("claude-in-chrome")] }
      const checks: ReadonlyArray<readonly [string, Partial<ClaudeLaunchInput>, boolean]> = [
        ["a task's first run", { chrome: true }, true],
        ["a resumed session with a model and effort", { chrome: true }, true],
        ["a task's first run", { chrome: false }, false],
        ["a review thread", { chrome: true }, false],
        ["a compaction", { chrome: true }, false],
        ["a task's first run", { chrome: true, tools: chromeOff }, false],
      ]
      for (const [name, own, want] of checks) assert.strictEqual(yield* chromeFlag(name, own), want)
      assert.isFalse((yield* claudeLaunch(first())).args.some((a) => a === "--chrome" || a === "--no-chrome"))
    }),
  )

  it.effect("HE-164: gives the assistant a dedicated settings subagent with its own settings MCP server, and hides it from regular runs", () =>
    Effect.gen(function* () {
      const served = { gh: true, desktop: false, settings: true }
      const asst = yield* claudeLaunch(first({ task: taskOf({ task_type: "assistant" }), served }))
      eq([asst.mcpServers?.[SETTINGS_SERVER], asst.mcpRun?.assistant, asst.mcpRun?.settings], [undefined, true, true])
      const allowedIdx = asst.args.indexOf("--allowedTools")
      assert.isTrue(allowedIdx >= 0 && asst.args.includes("--agents"))
      assert.include(asst.args.slice(allowedIdx + 1), `mcp__${SETTINGS_SERVER}`)
      const settingsAgent = (yield* agentsOf(asst.args))[SETTINGS_AGENT]
      assert.isDefined(settingsAgent)
      assert.isTrue(typeof settingsAgent?.["prompt"] === "string" && settingsAgent["prompt"].includes("`get_host_settings`"))
      eq(
        settingsAgent?.["disallowedTools"],
        SETTINGS_AGENT_KEPT_FROM.map((name) => `mcp__huntaway__${name}`),
      )
      const srv = { type: "http", url: "/api/mcp/RUN/settings", headers: { Authorization: "Bearer SECRET" }, timeout: 86_400_000 }
      eq(settingsAgent?.["mcpServers"], [{ [SETTINGS_SERVER]: srv }])

      const others: ReadonlyArray<Partial<ClaudeLaunchInput>> = [
        { task: taskOf() },
        { task: taskOf({ task_type: "routine" }) },
        { task: taskOf({ kind: "review" }) },
        { kind: "compact", task: taskOf({ task_type: "assistant", session_id: "S1" }) },
      ]
      for (const other of others) {
        const spec = yield* claudeLaunch(first({ ...other, served }))
        eq([spec.args.includes("--agents"), spec.mcpServers?.[SETTINGS_SERVER], spec.mcpRun?.settings], [false, undefined, undefined])
      }
    }),
  )
})
