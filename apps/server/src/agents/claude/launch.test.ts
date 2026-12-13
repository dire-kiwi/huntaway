import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { TaskId } from "@huntaway/contracts"
import type { PermissionMode } from "@huntaway/contracts"
import type { Rules } from "@huntaway/shared"
import { SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM } from "../../prompts/settingsAgent.ts"
import { defaultRuleSet } from "../rules.ts"
import { noRunTools, SETTINGS_SERVER, toolPrefix } from "./access.ts"
import { launchGoldens } from "./fixtures/launchSpecs.ts"
import type { LaunchGolden } from "./fixtures/launchSpecs.ts"
import { claudeLaunch, initializeLine, recordedEffort } from "./launch.ts"
import type { ClaudeLaunchInput } from "./launch.ts"

// The Claude launch against what the old server wrote for the same run (fixtures/launchSpecs.ts, recorded from
// huntaway's launch.ts): the arguments in order, the environment it adds, spec.json, the two prompt lines (or a
// compaction's plain prompt), mcp.json and mcp-run.json.

/** What each recorded case was set up with, beyond the defaults below. */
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

/** A launch's `--settings`, read. */
const settingsOf = (args: ReadonlyArray<string>) =>
  Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(args[args.indexOf("--settings") + 1] ?? "").pipe(Effect.orDie)

/** A launch asks for Code Mode (its `--settings` has an `env`). */
const asks = (spec: { readonly args: ReadonlyArray<string> }) => Effect.map(settingsOf(spec.args), (s) => typeof s === "object" && s !== null && "env" in s)

const inputOf = (golden: LaunchGolden, own: Partial<ClaudeLaunchInput>): ClaudeLaunchInput => ({
  run: "RUN",
  runDir: "/data/runs/RUN",
  kind: "prompt",
  task: { id: TaskId.make("TASK"), ...golden.task },
  cwd: golden.expected.cwd,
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
  prompt: golden.promptText,
  promptId: "PROMPT",
  systemPrompt: "",
  mcp: { url: "/api/mcp/RUN/", secret: "SECRET", manifest: golden.manifest },
  ...own,
})

const goldenOf = (name: string): LaunchGolden => {
  const golden = launchGoldens[name]
  if (golden === undefined) throw new Error(`no golden ${name}`)
  return golden
}

describe("claudeLaunch", () => {
  it("covers every recorded case", () => {
    assert.deepStrictEqual(Object.keys(cases).toSorted(), Object.keys(launchGoldens).toSorted())
  })

  for (const [name, golden] of Object.entries(launchGoldens)) {
    it.effect(`launches as the old server did: ${name}`, () =>
      Effect.gen(function* () {
        const spec = yield* claudeLaunch(inputOf(golden, cases[name] ?? {}))
        const want = golden.expected
        assert.strictEqual(spec.program, want.program)
        assert.deepStrictEqual(spec.args, want.args)
        assert.deepStrictEqual(Object.fromEntries(spec.env.toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))), want.env)
        // spec.json
        assert.deepStrictEqual({ args: spec.args, config_dir: spec.configDir, cwd: spec.cwd }, want.spec)
        assert.strictEqual(spec.prompt, want.prompt)
        assert.strictEqual(spec.promptId, want.awaited)
        assert.strictEqual(spec.input, want.input)
        assert.deepStrictEqual({ mcpServers: spec.mcpServers }, want.mcp)
        assert.deepStrictEqual(spec.mcpRun, want.mcpRun)
      }),
    )
  }

  it.effect("a run without a launcher has no hooks, and a server the board doesn't serve isn't offered", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const spec = yield* claudeLaunch({ ...inputOf(golden, {}), exe: null, served: { gh: false, desktop: false } })
      assert.isFalse(spec.args.includes("--settings"))
      // gh's read-only tools stay allowed, as they were whether or not the run had the server.
      assert.isFalse(spec.args.includes("mcp__docs"))
      assert.isTrue(spec.args.includes("mcp__gh__pr_view"))
      assert.deepStrictEqual(Object.keys(spec.mcpServers ?? {}), [])
    }),
  )

  // HE-102
  it.effect("a task's output style is a setting, beside the hooks or on its own", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const hooked = yield* claudeLaunch({ ...inputOf(golden, {}), outputStyle: "Explanatory" })
      const withHooks = yield* settingsOf(hooked.args)
      assert.deepInclude(withHooks, { outputStyle: "Explanatory" })
      assert.property(withHooks, "hooks")
      const alone = yield* claudeLaunch({ ...inputOf(golden, {}), exe: null, outputStyle: "Learning" })
      assert.deepStrictEqual(yield* settingsOf(alone.args), { outputStyle: "Learning" })
    }),
  )

  // HE-134
  it.effect("a learning subject's builder is a subagent on its own model, with the learning skills and without the thread's own tools", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const spec = yield* claudeLaunch({ ...inputOf(golden, {}), model: "sonnet", builder: { model: "claude-opus-5-5", inProject: true } })
      // The thread's own model is the run's; the builder's is its subagent's.
      assert.strictEqual(spec.args[spec.args.indexOf("--model") + 1], "sonnet")
      const agents = yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Record(Schema.String, Schema.Unknown))))(
        spec.args[spec.args.indexOf("--agents") + 1] ?? "",
      ).pipe(Effect.orDie)
      assert.deepStrictEqual(Object.keys(agents), ["learning-builder"])
      const builder = agents["learning-builder"] ?? {}
      assert.deepStrictEqual(
        [builder["model"], builder["skills"], builder["disallowedTools"]],
        [
          "claude-opus-5-5",
          ["learning-guide", "learning-quiz"],
          [
            "mcp__huntaway__quiz_ask",
            "mcp__huntaway__quiz_hint",
            "mcp__huntaway__quiz_mark",
            "mcp__huntaway__learning_finish",
            "mcp__huntaway__guide_answer",
            "mcp__huntaway__request_user_input",
          ],
        ],
      )
      assert.isTrue(typeof builder["description"] === "string" && typeof builder["prompt"] === "string")
      // Without one, the run is given no agents of the board's.
      assert.isFalse((yield* claudeLaunch(inputOf(golden, {}))).args.includes("--agents"))
      assert.isFalse((yield* claudeLaunch({ ...inputOf(golden, {}), builder: null })).args.includes("--agents"))
    }),
  )

  // HE-107
  it.effect("Code Mode is asked for in the settings, beside the hooks or on its own", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const env = { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" } }
      const hooked = yield* settingsOf((yield* claudeLaunch({ ...inputOf(golden, {}), codeMode: true })).args)
      assert.deepInclude(hooked, env)
      assert.property(hooked, "hooks")
      const alone = yield* claudeLaunch({ ...inputOf(golden, {}), exe: null, codeMode: true })
      assert.deepStrictEqual(yield* settingsOf(alone.args), env)
      // Not asked for, there is no `env`, nor its variable in the run's environment.
      const off = yield* claudeLaunch({ ...inputOf(golden, {}), codeMode: false })
      assert.notProperty(yield* settingsOf(off.args), "env")
      assert.isFalse(off.env.some(([k]) => k === "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"))
    }),
  )

  // HE-107
  it.effect("a resumed conversation asks for Code Mode as its session started, whatever the experiment says", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const resumed = (own: Partial<ClaudeLaunchInput>) => {
        const input = inputOf(golden, own)
        return claudeLaunch({ ...input, task: { ...input.task, session_id: "s1" } })
      }
      // Started in Code Mode, with the experiment since switched off: still asked for, or Claude Code won't resume it.
      const kept = yield* resumed({ codeMode: false, sessionCodeMode: true })
      assert.isTrue(kept.args.includes("--resume"))
      assert.isTrue(yield* asks(kept))
      // Started without, with the experiment on: not asked for (it would stay on the ordinary tools, and say so each run).
      assert.isFalse(yield* asks(yield* resumed({ codeMode: true, sessionCodeMode: false })))
      // A new conversation goes by the experiment alone.
      assert.isFalse(yield* asks(yield* claudeLaunch({ ...inputOf(golden, {}), codeMode: false, sessionCodeMode: true })))
    }),
  )

  // HE-145
  it.effect("a run starts with Claude in Chrome when asked, but a review, a compaction and a project that turns it off", () =>
    Effect.gen(function* () {
      const chrome = (name: string, own: Partial<ClaudeLaunchInput>) =>
        Effect.map(claudeLaunch(inputOf(goldenOf(name), { ...cases[name], ...own })), (spec) => spec.args.includes("--chrome"))
      assert.isTrue(yield* chrome("a task's first run", { chrome: true }))
      assert.isTrue(yield* chrome("a resumed session with a model and effort", { chrome: true }))
      // Off or left out, nothing is said (nor `--no-chrome`).
      assert.isFalse(yield* chrome("a task's first run", { chrome: false }))
      const unasked = yield* claudeLaunch(inputOf(goldenOf("a task's first run"), {}))
      assert.isFalse(unasked.args.some((a) => a === "--chrome" || a === "--no-chrome"))
      assert.isFalse(yield* chrome("a review thread", { chrome: true }))
      assert.isFalse(yield* chrome("a compaction", { chrome: true }))
      // As a project that turns the server `claude-in-chrome` off gives it (`AgentTools`: its name, prefixed).
      const off = { ...noRunTools, disallowed: [toolPrefix("claude-in-chrome")] }
      assert.isFalse(yield* chrome("a task's first run", { chrome: true, tools: off }))
    }),
  )

  // HE-34
  it.effect("a run gets the plugins' servers, a pre-approved one's tools allowed, but one its project turns off", () =>
    Effect.gen(function* () {
      const golden = goldenOf("a task's first run")
      const plugins = [
        { name: "notes", preApproved: true },
        { name: "asks", preApproved: false },
        { name: "off", preApproved: true },
      ]
      const tools = { ...noRunTools, disallowed: ["mcp__off"] }
      const spec = yield* claudeLaunch({ ...inputOf(golden, {}), tools, served: { gh: false, desktop: false, plugins } })
      assert.deepStrictEqual(spec.mcpServers, {
        notes: { type: "http", url: "/api/mcp/RUN/notes", headers: { Authorization: "Bearer SECRET" } },
        asks: { type: "http", url: "/api/mcp/RUN/asks", headers: { Authorization: "Bearer SECRET" } },
      })
      assert.isTrue(spec.args.includes("mcp__notes"))
      assert.isFalse(spec.args.includes("mcp__asks"))
    }),
  )

  it.effect("the initialize line names the board's in-process server", () =>
    Effect.gen(function* () {
      const line = yield* initializeLine("r1", { initializeResult: { protocolVersion: "2025-11-25" }, toolsListResult: { tools: [] } })
      assert.strictEqual(
        line,
        '{"type":"control_request","request_id":"huntaway-init-r1","request":{"subtype":"initialize","sdkMcpServers":["huntaway"],"sdkMcpServerConfigs":{"huntaway":{"timeout":86400000,"disableAutoBackground":true}},"sdkMcpServerManifests":{"huntaway":{"initializeResult":{"protocolVersion":"2025-11-25"},"toolsListResult":{"tools":[]}}}}}',
      )
    }),
  )

  // huntaway's a_run_keeps_the_effort_its_agent_was_given: Claude has no `minimal` or `ultra`; the agent's own default is "".
  it("keeps the effort its agent was given", () => {
    assert.deepStrictEqual([recordedEffort("minimal"), recordedEffort("ultra"), recordedEffort("high"), recordedEffort(null)], ["low", "max", "high", ""])
  })

  it.effect("HE-164: gives the assistant a dedicated settings subagent with its own settings MCP server, and hides it from regular runs", () =>
    Effect.gen(function* () {
      const base = goldenOf("a task's first run")
      const assistantSpec = yield* claudeLaunch(
        inputOf(base, {
          task: { id: TaskId.make("TASK"), kind: "task", task_type: "assistant", merging: false, session_id: null },
          served: { gh: true, desktop: false, settings: true },
        }),
      )
      // The `settings` MCP server is NOT attached to the assistant's top-level mcp.json; it lives inline on the `settings` subagent.
      assert.isUndefined(assistantSpec.mcpServers?.[SETTINGS_SERVER])
      assert.strictEqual(assistantSpec.mcpRun?.assistant, true)
      assert.strictEqual(assistantSpec.mcpRun?.settings, true)
      // Pre-approved via `--allowedTools ... mcp__settings`.
      const allowedIdx = assistantSpec.args.indexOf("--allowedTools")
      assert.isTrue(allowedIdx >= 0)
      assert.include(assistantSpec.args.slice(allowedIdx + 1), `mcp__${SETTINGS_SERVER}`)
      // `--agents` defines the `settings` subagent with its inline HTTP `settings` MCP server and disallowed assistant-conversation tools.
      const agentsIdx = assistantSpec.args.indexOf("--agents")
      assert.isTrue(agentsIdx >= 0)
      const parsed = yield* Schema.decodeEffect(
        Schema.fromJsonString(
          Schema.Record(
            Schema.String,
            Schema.Struct({
              description: Schema.String,
              prompt: Schema.String,
              disallowedTools: Schema.Array(Schema.String),
              mcpServers: Schema.Array(
                Schema.Record(
                  Schema.String,
                  Schema.Struct({
                    type: Schema.String,
                    url: Schema.String,
                    headers: Schema.Record(Schema.String, Schema.String),
                    timeout: Schema.Finite,
                  }),
                ),
              ),
            }),
          ),
        ),
      )(assistantSpec.args[agentsIdx + 1] ?? "").pipe(Effect.orDie)
      const settingsAgent = parsed[SETTINGS_AGENT]
      assert.isDefined(settingsAgent)
      assert.include(settingsAgent.prompt, "`get_host_settings`")
      assert.deepStrictEqual(
        settingsAgent.disallowedTools,
        SETTINGS_AGENT_KEPT_FROM.map((name) => `mcp__huntaway__${name}`),
      )
      assert.strictEqual(settingsAgent.mcpServers.length, 1)
      const entry = settingsAgent.mcpServers[0]?.[SETTINGS_SERVER]
      assert.deepStrictEqual(entry, {
        type: "http",
        url: "/api/mcp/RUN/settings",
        headers: { Authorization: "Bearer SECRET" },
        timeout: 86_400_000,
      })

      // Regular task, routine, review, and assistant compaction never get the settings subagent or settings server.
      for (const other of [
        inputOf(base, {
          task: { id: TaskId.make("TASK"), kind: "task", task_type: null, merging: false, session_id: null },
          served: { gh: true, desktop: false, settings: true },
        }),
        inputOf(base, {
          task: { id: TaskId.make("TASK"), kind: "task", task_type: "routine", merging: false, session_id: null },
          served: { gh: true, desktop: false, settings: true },
        }),
        inputOf(base, {
          task: { id: TaskId.make("TASK"), kind: "review", task_type: null, merging: false, session_id: null },
          served: { gh: true, desktop: false, settings: true },
        }),
        inputOf(base, {
          kind: "compact",
          task: { id: TaskId.make("TASK"), kind: "task", task_type: "assistant", merging: false, session_id: "S1" },
          served: { gh: true, desktop: false, settings: true },
        }),
      ]) {
        const spec = yield* claudeLaunch(other)
        assert.isFalse(spec.args.includes("--agents"))
        assert.isUndefined(spec.mcpServers?.[SETTINGS_SERVER])
        assert.isUndefined(spec.mcpRun?.settings)
      }
    }),
  )
})
