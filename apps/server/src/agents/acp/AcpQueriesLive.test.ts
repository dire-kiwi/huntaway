import { NodeServices } from "@effect/platform-node"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Result, Schema } from "effect"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { tempDir, TestBoard, TestPlatform } from "@huntaway/testing"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AgentConfigs } from "../../profiles/AgentConfigs.ts"
import { AcpModelsScript, AcpQueries, AcpUnavailable, ModelListing, modelsFromListing, signInReason, titleFromTurn } from "../AcpQueries.ts"
import { AcpQueriesLive } from "./AcpQueriesLive.ts"
import { antigravityLimits } from "./usage.ts"

// An ACP config's models (HE-69): what `acp-run --list-models` prints read as the board's models, the live layer
// against a stand-in launcher (a shell script that records what it was given and prints the listing), and the test
// layer behind `configs.models`.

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
  '{"models":[{"id":"gemini-3-pro","name":"Gemini 3 Pro","description":"The smartest"},{"id":"gemini-3-flash","name":"Gemini 3 Flash","description":null}],' +
  '"current":"gemini-3-flash","efforts":["low","high"],"default_effort":"high"}'

const MODELS = [
  { id: "gemini-3-pro", name: "Gemini 3 Pro", description: "The smartest", is_default: false, efforts: ["low", "high"], default_effort: "high" },
  { id: "gemini-3-flash", name: "Gemini 3 Flash", description: null, is_default: true, efforts: ["low", "high"], default_effort: "high" },
]

/** A launcher that records its arguments, its folder, GEMINI_HOME, the spec it was given (and stdin for a turn) in `<dir>/seen`, then prints `out` and exits `code`. */
const launcher = (dir: string, out: string, code: number) =>
  `#!/bin/sh
spec="$2"
[ "$2" = "--list-models" ] && spec="$3"
{ for a in "$@"; do printf '%s\\n' "[$a]"; done; echo "cwd=$(pwd)"; echo "home=$GEMINI_HOME"; cat "$spec"; echo; [ "$2" != "--list-models" ] && echo "in=$(cat)"; } >> ${dir}/seen
printf '%s\\n' '${out}'
echo "stderr says why" >&2
exit ${code}
`

const withLauncher = (out: string, code = 0) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    yield* fs.writeFileString(`${dir}/huntaway`, launcher(dir, out, code)).pipe(Effect.orDie)
    yield* fs.chmod(`${dir}/huntaway`, 0o755).pipe(Effect.orDie)
    return dir
  })

const live = (exe: string | null, home: string) =>
  AcpQueriesLive.pipe(Layer.provideMerge(AgentConfigRepo.layer), Layer.provideMerge(TestPlatform({ exe, home })))

/** Why the live layer, with launcher `exe`, can't list an ACP config's models. */
const reason = (exe: string | null) =>
  Effect.gen(function* () {
    const e = yield* Effect.flip((yield* AcpQueries).models(config()))
    return e.reason
  }).pipe(Effect.provide(live(exe, "/home/me")))

/** What `agy usage --json` (1.5.25) printed, without its descriptions. */
const USAGE =
  '{"conversation_id":"","status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[' +
  '{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9860857725143433,"reset_time":"2026-12-14T03:03:12Z"},' +
  '{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9443432688713074,"reset_time":"2026-12-07T08:03:12Z"}]},' +
  '{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},' +
  '{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}'

const LIMITS = [
  { id: "gemini-5h", label: "Gemini · 5-hour", group: "Gemini", percent: 5.6, resets_at: Timestamp.make("2026-12-07T08:03:12Z") },
  { id: "gemini-weekly", label: "Gemini · Weekly", group: "Gemini", percent: 1.4, resets_at: Timestamp.make("2026-12-14T03:03:12Z") },
  { id: "3p-5h", label: "Claude and GPT · 5-hour", group: "Claude and GPT", percent: 0, resets_at: null },
  { id: "3p-weekly", label: "Claude and GPT · Weekly", group: "Claude and GPT", percent: 0, resets_at: null },
]

/** An `agy` in `<dir>` that records its arguments, its HOME and the sign-in it finds there in `<dir>/seen`. */
const withAgy = (out: string, err = "", code = 0) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    const script = `#!/bin/sh
{ echo "$*"; echo "$HOME"; cat "$HOME/.gemini/antigravity-cli/antigravity-oauth-token" 2>/dev/null || echo none; } > ${dir}/seen
printf '%s\\n' '${out}'
printf '%s\\n' '${err}' >&2
exit ${code}
`
    yield* fs.writeFileString(`${dir}/agy`, script).pipe(Effect.orDie)
    yield* fs.chmod(`${dir}/agy`, 0o755).pipe(Effect.orDie)
    return dir
  })

/** Why the limits of a config that runs `command` can't be read. */
const why = (command: string) =>
  Effect.gen(function* () {
    return (yield* Effect.flip((yield* AcpQueries).limits(config({ command })))).reason
  }).pipe(Effect.provide(live(null, "/home/me")))

const failedReason = (a: { readonly reply: Result.Result<string, string> }) => (Result.isFailure(a.reply) ? a.reply.failure : "")

describe("AcpQueries", () => {
  it("reads acp-run --list-models' line as the config's models, the current one the default", () => {
    assert.deepStrictEqual(modelsFromListing(`\n${LISTING}\n`), MODELS)
    assert.deepStrictEqual(modelsFromListing('noise\n{"models":[],"current":null,"efforts":[],"default_effort":null}'), [])
    assert.strictEqual(modelsFromListing('{"models":"no"}'), null)
    assert.strictEqual(modelsFromListing(""), null)
    // The contract, as the adapter prints it.
    assert.isTrue(Schema.is(ModelListing)({ models: [{ id: "a", name: "A", description: null }], current: "a", efforts: [], default_effort: null }))
  })

  it("says how to sign in, Antigravity's way or a custom agent's", () => {
    assert.include(signInReason(null), "sign in by running `agy` once")
    assert.include(signInReason("agy acp"), "`agy`")
    assert.include(signInReason("my-agent --acp"), "my-agent isn't signed in")
  })

  it.live("asks the launcher with a spec in a fresh folder, the config's command line and home; keeps them 10 minutes", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* withLauncher(LISTING)
      const listed = yield* Effect.gen(function* () {
        const queries = yield* AcpQueries
        const first = yield* queries.models(config({ command: "agy acp --verbose" }))
        // Kept: asked once.
        yield* queries.models(config({ command: "agy acp --verbose" }))
        return first
      }).pipe(Effect.provide(live(`${dir}/huntaway`, "/home/me")))
      assert.deepStrictEqual(listed, MODELS)
      const seen = (yield* fs.readFileString(`${dir}/seen`).pipe(Effect.orDie)).trim().split("\n")
      assert.deepStrictEqual(seen.slice(0, 2), ["[acp-run]", "[--list-models]"])
      const cwd = seen[3]?.slice("cwd=".length) ?? ""
      assert.strictEqual(seen[2], `[${cwd}/spec.json]`)
      assert.strictEqual(seen[4], "home=/home/me/.gemini-work")
      assert.deepStrictEqual(yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(seen[5] ?? "null").pipe(Effect.orDie), {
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
      assert.strictEqual(seen.length, 6, "asked once")
      assert.isFalse(yield* fs.exists(cwd).pipe(Effect.orDie), "its folder goes")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live("an agent that needs a sign-in, a failure, a listing that doesn't read, and no launcher are unavailable", () =>
    Effect.gen(function* () {
      assert.include(yield* reason(`${yield* withLauncher("", 3)}/huntaway`), "sign in by running `agy` once")
      assert.strictEqual(yield* reason(`${yield* withLauncher("", 1)}/huntaway`), "stderr says why")
      assert.strictEqual(yield* reason(`${yield* withLauncher("nope")}/huntaway`), "the agent's models didn't read")
      assert.include(yield* reason(null), "launcher")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it("reads agy usage --json's groups, each one's 5-hour limit first, with no reset for an untouched one", () => {
    assert.deepStrictEqual(antigravityLimits(`${USAGE}\n`), LIMITS)
    assert.isNull(antigravityLimits('{"status":"SUCCESS","command":{"data":{"groups":[]}}}'))
    assert.isNull(antigravityLimits('{"status":"ERROR"}'))
    assert.isNull(antigravityLimits("nope"))
  })

  it.live("asks agy usage about the account of the config's folder, in a home that goes with its copy of the sign-in", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* withAgy(USAGE)
      const ask = (config_dir: string) =>
        Effect.gen(function* () {
          const limits = yield* (yield* AcpQueries).limits(config({ command: `${dir}/agy acp --verbose`, config_dir }))
          assert.deepStrictEqual(limits, LIMITS)
          const [args, home, token] = (yield* fs.readFileString(`${dir}/seen`)).split("\n")
          assert.strictEqual(args, "usage --json")
          return { home: home ?? "", token }
        }).pipe(Effect.provide(live(null, dir)))
      yield* fs.makeDirectory(`${dir}/work/antigravity-acp`, { recursive: true })
      yield* fs.writeFileString(`${dir}/work/antigravity-acp/antigravity-oauth-token`, "work-token\n")
      const work = yield* ask("~/work")
      assert.strictEqual(work.token, "work-token")
      assert.isFalse(yield* fs.exists(work.home), "the copy goes")
      // A folder that isn't signed in is never asked about with the user's own sign-in.
      yield* fs.makeDirectory(`${dir}/.gemini/antigravity-cli`, { recursive: true })
      yield* fs.writeFileString(`${dir}/.gemini/antigravity-cli/antigravity-oauth-token`, "own-token\n")
      assert.strictEqual((yield* ask("~/other")).token, "none")
      // The agent's own folder is the user's: its home isn't changed.
      const environment = yield* ask("")
      assert.strictEqual((yield* ask("~/.gemini/")).home, environment.home)
      assert.isFalse(environment.home.includes("huntaway-agy-"))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live("says why an account's limits can't be read", () =>
    Effect.gen(function* () {
      const signedOut = yield* withAgy("", "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.", 1)
      assert.include(yield* why(`${signedOut}/agy acp`), "isn't signed in")
      assert.include(yield* why(`${yield* withAgy("", 'Error: unexpected argument "usage".', 2)}/agy acp`), "1.5.22")
      assert.strictEqual(yield* why(`${yield* withAgy("", "Error: no network", 1)}/agy acp`), "Error: no network")
      assert.strictEqual(yield* why(`${yield* withAgy("{}")}/agy acp`), "Antigravity's limits didn't read")
      assert.strictEqual(yield* why("my-agent --acp"), "Only Antigravity's limits can be read")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it("reads an acp-run title turn's reply, model usage and failure", () => {
    const ok = [
      '{"method":"thread/started","params":{"thread":{"id":"s1"}}}',
      '{"method":"huntaway/model","params":{"model":"gemini-3-flash"}}',
      '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Fix login flow"}}}',
      '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":120,"cachedInputTokens":20,"outputTokens":10},"last":{}}}}',
      '{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}',
    ].join("\n")
    const turn = titleFromTurn(ok)
    assert.strictEqual(turn.title, "Fix login flow")
    assert.isTrue(turn.completed)
    assert.isNull(turn.error)
    assert.strictEqual(turn.spent?.runtime, "acp")
    assert.strictEqual(turn.spent?.models["gemini-3-flash"]?.input, 100)
    assert.strictEqual(turn.spent?.models["gemini-3-flash"]?.cache_read, 20)
    assert.strictEqual(turn.spent?.models["gemini-3-flash"]?.output, 10)

    const failed = titleFromTurn('{"method":"turn/completed","params":{"turn":{"id":"t1","status":"failed","error":{"message":"quota exceeded"}}}}')
    assert.deepStrictEqual([failed.completed, failed.error], [true, "quota exceeded"])
    const incomplete = titleFromTurn('{"method":"thread/started","params":{"thread":{"id":"s1"}}}')
    assert.deepStrictEqual([incomplete.completed, incomplete.error], [false, null])
  })

  it.live("writes a title through acp-run with cheap_model in a fresh folder, and handles failures", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const out = [
        '{"method":"huntaway/model","params":{"model":"gemini-3-flash"}}',
        '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Fix auto titles"}}}',
        '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":50,"outputTokens":8},"last":{}}}}',
        '{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}',
      ].join("\n")
      const dir = yield* withLauncher(out)
      const answer = yield* Effect.gen(function* () {
        return yield* (yield* AcpQueries).title(config({ command: "agy acp --verbose" }), "Write a title.", "<task>x</task>")
      }).pipe(Effect.provide(live(`${dir}/huntaway`, "/home/me")))
      assert.deepStrictEqual(answer.reply, Result.succeed("Fix auto titles"))
      assert.strictEqual(answer.spent?.runtime, "acp")
      assert.strictEqual(answer.spent?.models["gemini-3-flash"]?.output, 8)
      const seen = (yield* fs.readFileString(`${dir}/seen`).pipe(Effect.orDie)).trim().split("\n")
      assert.strictEqual(seen[0], "[acp-run]")
      const cwd = seen[2]?.slice("cwd=".length) ?? ""
      assert.strictEqual(seen[1], `[${cwd}/spec.json]`)
      assert.strictEqual(seen[3], "home=/home/me/.gemini-work")
      assert.deepStrictEqual(yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(seen[4] ?? "null").pipe(Effect.orDie), {
        cwd,
        program: "agy",
        args: ["acp", "--verbose"],
        session_id: null,
        model: null,
        effort: null,
        cheap_model: true,
        mode: "default",
        system_prompt: "Write a title.",
        input: false,
        requests_on_output: false,
        mcp_servers: [],
      })
      assert.strictEqual(seen[5], "in=<task>x</task>")
      assert.isFalse(yield* fs.exists(cwd).pipe(Effect.orDie), "its folder goes")

      // Failures: signed out, non-zero exit, turn error, incomplete exit, and no launcher.
      const askFail = (exe: string | null) =>
        Effect.gen(function* () {
          return yield* (yield* AcpQueries).title(config(), "Write a title.", "<task>x</task>")
        }).pipe(Effect.provide(live(exe, "/home/me")))
      assert.include(failedReason(yield* askFail(`${yield* withLauncher("", 3)}/huntaway`)), "sign in by running `agy` once")
      assert.deepStrictEqual((yield* askFail(`${yield* withLauncher("", 1)}/huntaway`)).reply, Result.fail("stderr says why"))
      const turnErr = yield* withLauncher('{"method":"turn/completed","params":{"turn":{"status":"failed","error":{"message":"boom"}}}}')
      assert.deepStrictEqual((yield* askFail(`${turnErr}/huntaway`)).reply, Result.fail("boom"))
      assert.deepStrictEqual((yield* askFail(`${yield* withLauncher("")}/huntaway`)).reply, Result.fail("acp-run exited before writing a title"))
      assert.include(failedReason(yield* askFail(null)), "launcher")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("configs.models' test layer: an ACP config's scripted models, null for another agent's", () =>
    Effect.gen(function* () {
      const configs = yield* AgentConfigs
      const queries = yield* AcpQueries
      const script = yield* AcpModelsScript
      const acp = yield* configs.create({ name: "g", agent: "acp" })
      const claude = yield* configs.create({ name: "c" })
      assert.deepStrictEqual(yield* queries.configModels(acp.id), [])
      yield* script.set(Result.succeed(MODELS))
      assert.deepStrictEqual(yield* queries.configModels(acp.id), MODELS)
      assert.strictEqual(yield* queries.configModels(claude.id), null)
      yield* script.set(Result.fail(new AcpUnavailable({ reason: "signed out" })))
      assert.strictEqual((yield* Effect.flip(queries.configModels(acp.id)))._tag, "AcpUnavailable")
      assert.strictEqual((yield* Effect.flip(queries.configModels(AgentConfigId.make("gone"))))._tag, "AgentConfigNotFound")
    }).pipe(Effect.provide(TestBoard())),
  )
})
