import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { tempDir, TestBoard, TestPlatform } from "@huntaway/testing"
import { Effect, FileSystem, Layer, Result, Schema } from "effect"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AgentConfigs } from "../../profiles/AgentConfigs.ts"
import { AcpModelsScript, AcpQueries, AcpUnavailable, ModelListing, modelsFromListing, signInReason, titleFromTurn } from "../AcpQueries.ts"
import { AcpQueriesLive } from "./AcpQueriesLive.ts"
import { antigravityLimits } from "./usage.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)

const config = (fields: Partial<AgentConfigRow> = {}): AgentConfigRow => ({
  id: AgentConfigId.make("g"),
  name: "Gemini",
  config_dir: "~/.gemini-work",
  agent: "acp",
  command: null,
  show_usage: false,
  restart_window: false,
  api_url: null,
  has_api_key: false,
  has_management_key: false,
  created_at: Timestamp.make("2026-11-21T00:00:00.000Z"),
  ...fields,
})

const LISTING =
  '{"models":[{"id":"gemini-3-pro","name":"Gemini 3 Pro","description":"The smartest"},{"id":"gemini-3-flash","name":"Gemini 3 Flash","description":null}],"current":"gemini-3-flash","efforts":["low","high"],"default_effort":"high"}'
const MODELS = [
  { id: "gemini-3-pro", name: "Gemini 3 Pro", description: "The smartest", is_default: false, efforts: ["low", "high"], default_effort: "high" },
  { id: "gemini-3-flash", name: "Gemini 3 Flash", description: null, is_default: true, efforts: ["low", "high"], default_effort: "high" },
]
const USAGE =
  '{"conversation_id":"","status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9860857725143433,"reset_time":"2026-12-14T03:03:12Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9443432688713074,"reset_time":"2026-12-07T08:03:12Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}'
const LIMITS = [
  { id: "gemini-5h", label: "Gemini · 5-hour", group: "Gemini", percent: 5.6, resets_at: Timestamp.make("2026-12-07T08:03:12Z") },
  { id: "gemini-weekly", label: "Gemini · Weekly", group: "Gemini", percent: 1.4, resets_at: Timestamp.make("2026-12-14T03:03:12Z") },
  { id: "3p-5h", label: "Claude and GPT · 5-hour", group: "Claude and GPT", percent: 0, resets_at: null },
  { id: "3p-weekly", label: "Claude and GPT · Weekly", group: "Claude and GPT", percent: 0, resets_at: null },
]

const withScript = (name: string, body: (dir: string) => string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    yield* fs.writeFileString(`${dir}/${name}`, body(dir)).pipe(Effect.orDie)
    yield* fs.chmod(`${dir}/${name}`, 0o755).pipe(Effect.orDie)
    return dir
  })

const withLauncher = (out: string, code = 0) =>
  withScript(
    "huntaway",
    (dir) =>
      `#!/bin/sh\nspec="$2"; [ "$2" = "--list-models" ] && spec="$3"\n{ for a in "$@"; do printf '%s\\n' "[$a]"; done; echo "cwd=$(pwd)"; echo "home=$GEMINI_HOME"; cat "$spec"; echo; [ "$2" != "--list-models" ] && echo "in=$(cat)"; } >> ${dir}/seen\nprintf '%s\\n' '${out}'; echo "stderr says why" >&2; exit ${code}\n`,
  )
const withAgy = (out: string, err = "", code = 0) =>
  withScript(
    "agy",
    (dir) =>
      `#!/bin/sh\n{ echo "$*"; echo "$HOME"; cat "$HOME/.gemini/antigravity-cli/antigravity-oauth-token" 2>/dev/null || echo none; } > ${dir}/seen\nprintf '%s\\n' '${out}'; printf '%s\\n' '${err}' >&2; exit ${code}\n`,
  )

const live = (exe: string | null, home = "/home/me") =>
  AcpQueriesLive.pipe(Layer.provideMerge(AgentConfigRepo.layer), Layer.provideMerge(TestPlatform({ exe, home })))
const decodeJson = (s: string) => Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(s).pipe(Effect.orDie)
const modelReason = (exe: string | null) =>
  Effect.flatMap(AcpQueries, (q) => Effect.flip(q.models(config()))).pipe(
    Effect.map((e) => e.reason),
    Effect.provide(live(exe)),
  )
const limitReason = (command: string) =>
  Effect.flatMap(AcpQueries, (q) => Effect.flip(q.limits(config({ command })))).pipe(
    Effect.map((e) => e.reason),
    Effect.provide(live(null)),
  )
const askTitle = (exe: string | null, cfg = config()) =>
  Effect.flatMap(AcpQueries, (q) => q.title(cfg, "Write a title.", "<task>x</task>")).pipe(Effect.provide(live(exe)))
const failedReason = (a: { readonly reply: Result.Result<string, string> }) => (Result.isFailure(a.reply) ? a.reply.failure : "")
const baseSpec = (cwd: string) => ({
  cwd,
  program: "agy",
  args: ["acp", "--verbose"],
  session_id: null,
  model: null,
  effort: null,
  mode: "default",
  system_prompt: "",
  input: false,
  requests_on_output: false,
  mcp_servers: [],
})

describe("AcpQueries", () => {
  it("parses listings, sign-in reasons, usage limits, and title turns", () => {
    eq(modelsFromListing(`\n${LISTING}\n`), MODELS)
    eq(modelsFromListing('noise\n{"models":[],"current":null,"efforts":[],"default_effort":null}'), [])
    eq([modelsFromListing('{"models":"no"}'), modelsFromListing("")], [null, null])
    assert.isTrue(Schema.is(ModelListing)({ models: [{ id: "a", name: "A", description: null }], current: "a", efforts: [], default_effort: null }))

    assert.include(signInReason(null), "sign in by running `agy` once")
    assert.include(signInReason("agy acp"), "`agy`")
    assert.include(signInReason("my-agent --acp"), "my-agent isn't signed in")

    eq(antigravityLimits(`${USAGE}\n`), LIMITS)
    eq(
      [antigravityLimits('{"status":"SUCCESS","command":{"data":{"groups":[]}}}'), antigravityLimits('{"status":"ERROR"}'), antigravityLimits("nope")],
      [null, null, null],
    )

    const okTurn = titleFromTurn(
      [
        '{"method":"thread/started","params":{"thread":{"id":"s1"}}}',
        '{"method":"huntaway/model","params":{"model":"gemini-3-flash"}}',
        '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Fix login flow"}}}',
        '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":120,"cachedInputTokens":20,"outputTokens":10},"last":{}}}}',
        '{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}',
      ].join("\n"),
    )
    const m = okTurn.spent?.models["gemini-3-flash"]
    eq(
      [okTurn.title, okTurn.completed, okTurn.error, okTurn.spent?.runtime, m?.input, m?.cache_read, m?.output],
      ["Fix login flow", true, null, "acp", 100, 20, 10],
    )
    const failed = titleFromTurn('{"method":"turn/completed","params":{"turn":{"id":"t1","status":"failed","error":{"message":"quota exceeded"}}}}')
    const incomplete = titleFromTurn('{"method":"thread/started","params":{"thread":{"id":"s1"}}}')
    eq([failed.completed, failed.error, incomplete.completed, incomplete.error], [true, "quota exceeded", false, null])
  })

  it.live("lists models via launcher (cached 10m), writes titles with cheap_model, and reports failures", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* withLauncher(LISTING)
      const listed = yield* Effect.gen(function* () {
        const q = yield* AcpQueries
        const first = yield* q.models(config({ command: "agy acp --verbose" }))
        yield* q.models(config({ command: "agy acp --verbose" }))
        return first
      }).pipe(Effect.provide(live(`${dir}/huntaway`)))
      eq(listed, MODELS)
      const seen = (yield* fs.readFileString(`${dir}/seen`).pipe(Effect.orDie)).trim().split("\n")
      const cwd = seen[3]?.slice("cwd=".length) ?? ""
      eq([seen.slice(0, 3), seen[4], seen.length], [["[acp-run]", "[--list-models]", `[${cwd}/spec.json]`], "home=/home/me/.gemini-work", 6])
      eq(yield* decodeJson(seen[5] ?? "null"), baseSpec(cwd))
      assert.isFalse(yield* fs.exists(cwd).pipe(Effect.orDie), "its folder goes")

      assert.include(yield* modelReason(`${yield* withLauncher("", 3)}/huntaway`), "sign in by running `agy` once")
      is(yield* modelReason(`${yield* withLauncher("", 1)}/huntaway`), "stderr says why")
      is(yield* modelReason(`${yield* withLauncher("nope")}/huntaway`), "the agent's models didn't read")
      assert.include(yield* modelReason(null), "launcher")

      const out = [
        '{"method":"huntaway/model","params":{"model":"gemini-3-flash"}}',
        '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Fix auto titles"}}}',
        '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":50,"outputTokens":8},"last":{}}}}',
        '{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}',
      ].join("\n")
      const tDir = yield* withLauncher(out)
      const answer = yield* askTitle(`${tDir}/huntaway`, config({ command: "agy acp --verbose" }))
      eq([answer.reply, answer.spent?.runtime, answer.spent?.models["gemini-3-flash"]?.output], [Result.succeed("Fix auto titles"), "acp", 8])
      const tSeen = (yield* fs.readFileString(`${tDir}/seen`).pipe(Effect.orDie)).trim().split("\n")
      const tCwd = tSeen[2]?.slice("cwd=".length) ?? ""
      eq([tSeen[0], tSeen[1], tSeen[3], tSeen[5]], ["[acp-run]", `[${tCwd}/spec.json]`, "home=/home/me/.gemini-work", "in=<task>x</task>"])
      eq(yield* decodeJson(tSeen[4] ?? "null"), { ...baseSpec(tCwd), cheap_model: true, system_prompt: "Write a title." })
      assert.isFalse(yield* fs.exists(tCwd).pipe(Effect.orDie), "its folder goes")

      assert.include(failedReason(yield* askTitle(`${yield* withLauncher("", 3)}/huntaway`)), "sign in by running `agy` once")
      eq((yield* askTitle(`${yield* withLauncher("", 1)}/huntaway`)).reply, Result.fail("stderr says why"))
      const turnErr = yield* withLauncher('{"method":"turn/completed","params":{"turn":{"status":"failed","error":{"message":"boom"}}}}')
      eq((yield* askTitle(`${turnErr}/huntaway`)).reply, Result.fail("boom"))
      eq((yield* askTitle(`${yield* withLauncher("")}/huntaway`)).reply, Result.fail("acp-run exited before writing a title"))
      assert.include(failedReason(yield* askTitle(null)), "launcher")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live("reads agy usage limits per config folder and reports failure reasons", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* withAgy(USAGE)
      const ask = (config_dir: string) =>
        Effect.gen(function* () {
          eq(yield* (yield* AcpQueries).limits(config({ command: `${dir}/agy acp --verbose`, config_dir })), LIMITS)
          const [args, home, token] = (yield* fs.readFileString(`${dir}/seen`)).split("\n")
          is(args, "usage --json")
          return { home: home ?? "", token }
        }).pipe(Effect.provide(live(null, dir)))
      yield* fs.makeDirectory(`${dir}/work/antigravity-acp`, { recursive: true })
      yield* fs.writeFileString(`${dir}/work/antigravity-acp/antigravity-oauth-token`, "work-token\n")
      const work = yield* ask("~/work")
      eq([work.token, yield* fs.exists(work.home)], ["work-token", false])
      yield* fs.makeDirectory(`${dir}/.gemini/antigravity-cli`, { recursive: true })
      yield* fs.writeFileString(`${dir}/.gemini/antigravity-cli/antigravity-oauth-token`, "own-token\n")
      is((yield* ask("~/other")).token, "none")
      const env = yield* ask("")
      eq([(yield* ask("~/.gemini/")).home, env.home.includes("huntaway-agy-")], [env.home, false])

      const signedOut = yield* withAgy("", "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.", 1)
      assert.include(yield* limitReason(`${signedOut}/agy acp`), "isn't signed in")
      assert.include(yield* limitReason(`${yield* withAgy("", 'Error: unexpected argument "usage".', 2)}/agy acp`), "1.5.22")
      is(yield* limitReason(`${yield* withAgy("", "Error: no network", 1)}/agy acp`), "Error: no network")
      is(yield* limitReason(`${yield* withAgy("{}")}/agy acp`), "Antigravity's limits didn't read")
      is(yield* limitReason("my-agent --acp"), "Only Antigravity's limits can be read")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("configs.models' test layer: an ACP config's scripted models, null for another agent's", () =>
    Effect.gen(function* () {
      const configs = yield* AgentConfigs
      const queries = yield* AcpQueries
      const script = yield* AcpModelsScript
      const acp = yield* configs.create({ name: "g", agent: "acp" })
      const claude = yield* configs.create({ name: "c" })
      eq(yield* queries.configModels(acp.id), [])
      yield* script.set(Result.succeed(MODELS))
      eq([yield* queries.configModels(acp.id), yield* queries.configModels(claude.id)], [MODELS, null])
      yield* script.set(Result.fail(new AcpUnavailable({ reason: "signed out" })))
      is((yield* Effect.flip(queries.configModels(acp.id)))._tag, "AcpUnavailable")
      is((yield* Effect.flip(queries.configModels(AgentConfigId.make("gone"))))._tag, "AgentConfigNotFound")
    }).pipe(Effect.provide(TestBoard())),
  )
})
