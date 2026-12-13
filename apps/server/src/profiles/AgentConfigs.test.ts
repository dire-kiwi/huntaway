import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Redacted, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { AgentConfig, AgentConfigId, AgentConfigPatch } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigRepo } from "./AgentConfigRepo.ts"
import { AgentConfigs } from "./AgentConfigs.ts"
import { Profiles } from "./Profiles.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const insertTask = (profileId: string, columns: { readonly claude_config_id?: string; readonly session_id?: string; readonly running?: number }) =>
  Effect.flatMap(Db, ({ sql }) => {
    const id = `t-${profileId}-${columns.session_id ?? ""}-${columns.running ?? 0}`
    return Effect.as(
      sql`INSERT INTO tasks ${sql.insert({ id, profile_id: profileId, title: "t", last_activity_at: "", created_at: "", updated_at: "", ...columns })}`,
      id,
    )
  }).pipe(Effect.orDie)
const json = (v: unknown) => Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(v).pipe(Effect.orDie)
const reason = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) =>
  Effect.map(Effect.flip(eff), (e) => ("reason" in e && typeof e.reason === "string" ? e.reason : e._tag))
type Env = AgentConfigs | AgentConfigRepo | Profiles | Db | Events | FileSystem.FileSystem | Scope.Scope
const cfgTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Env>, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(TestBoard())))

describe("AgentConfigs", () => {
  cfgTest("keeps a config's proxy keys write-only", function* () {
    const configs = yield* AgentConfigs
    const cfg = yield* configs.create({ name: "pool", api_url: " http://10.0.0.7:8317/ ", api_key: "sk-1" })
    const upd = (p: AgentConfigPatch) => configs.update(cfg.id, p)
    eq([cfg.api_url, cfg.has_api_key, cfg.has_management_key, "api_key" in cfg || "management_key" in cfg], ["http://10.0.0.7:8317", true, false, false])
    const cfg2 = yield* upd({ management_key: "mk", show_usage: true })
    const listed = yield* json(yield* configs.list)
    const keys = yield* (yield* AgentConfigRepo).keys(cfg.id)
    eq([cfg2.has_api_key, cfg2.has_management_key, cfg2.show_usage, listed.includes("sk-1") || listed.includes('"mk"')], [true, true, true, false])
    eq([keys.api_key && Redacted.value(keys.api_key), keys.management_key && Redacted.value(keys.management_key)], ["sk-1", "mk"])
    for (const c of [
      { patch: { api_url: "ftp://x" }, want: "api_url must be an http:// or https:// URL" },
      { patch: { api_url: "nope" }, want: "api_url isn't a URL" },
      { patch: { agent: "codex" as const }, want: "a proxy is for Claude Code configs; clear api_url first" },
    ])
      is(yield* reason(upd(c.patch)), c.want)
    const cfg3 = yield* upd({ api_url: "", api_key: null, management_key: " " })
    eq([cfg3.api_url, cfg3.has_api_key, cfg3.has_management_key, (yield* upd({ agent: "codex" })).agent], [null, false, false, "codex"])
    is(yield* reason(upd({ api_url: "http://x:1" })), "a proxy is for Claude Code configs; clear api_url first")
    is(yield* reason(configs.create({ name: "cx", agent: "codex", api_url: "http://x:1" })), "a proxy is for Claude Code configs")
  })
  cfgTest("refuses fields of the wrong type and a blank name, and takes an empty folder", function* () {
    for (const bad of [{ config_dir: 3 }, { config_dir: null }, { name: false }, { agent: 1 }, { agent: "gemini" }]) {
      is((yield* Effect.result(Schema.decodeUnknownEffect(AgentConfigPatch)(bad)))._tag, "Failure")
    }
    const configs = yield* AgentConfigs
    const cfg = yield* configs.create({ name: "c", config_dir: " /claude/c " })
    eq(
      [cfg.config_dir, yield* reason(configs.update(cfg.id, { name: " " })), yield* reason(configs.create({ name: " " }))],
      ["/claude/c", "name is required", "name is required"],
    )
    eq(
      [(yield* configs.update(cfg.id, { config_dir: "" })).config_dir, (yield* Effect.flip(configs.update(AgentConfigId.make("gone"), {})))._tag],
      ["", "AgentConfigNotFound"],
    )
  })
  cfgTest("shows the proxy its folder's settings.json sends Claude Code to", function* () {
    const [fs, configs, dir] = [yield* FileSystem.FileSystem, yield* AgentConfigs, yield* tempDir]
    const settings = `${dir}/settings.json`
    const cfg = yield* configs.create({ name: "personal", config_dir: dir })
    const url = Effect.map(configs.list, (list) => list.find((c) => c.id === cfg.id)?.settings_api_url)
    is(yield* url, null)
    yield* fs.writeFileString(settings, yield* json({ env: { FOO: "1" } }))
    is(yield* url, null)
    yield* fs.writeFileString(settings, yield* json({ env: { ANTHROPIC_BASE_URL: " http://192.168.50.206:8317/ ", ANTHROPIC_AUTH_TOKEN: "sk-x" } }))
    eq([yield* url, (yield* json(yield* configs.list)).includes("sk-x")], ["http://192.168.50.206:8317", false])
    for (const text of [yield* json({ env: { ANTHROPIC_BASE_URL: "nope" } }), "{"]) {
      yield* fs.writeFileString(settings, text)
      is(yield* url, null, text)
    }
    yield* fs.writeFileString(settings, yield* json({ env: { ANTHROPIC_BASE_URL: "http://10.0.0.6:8317" } }))
    is((yield* configs.update(cfg.id, { agent: "codex" })).settings_api_url, null)
  })
  cfgTest("is sent with the fields its wire type declares and never its keys", function* () {
    const configs = yield* AgentConfigs
    const cfg = yield* configs.create({ name: "c", api_url: "http://proxy", api_key: "the-key", management_key: "the-management-key" })
    eq(Object.keys(cfg).toSorted(), Object.keys(AgentConfig.fields).toSorted())
    for (const text of [yield* json(cfg), yield* json(yield* configs.list)]) {
      assert.isTrue(text.includes('"has_api_key":true') && text.includes('"has_management_key":true'), text)
      assert.isFalse(text.includes("the-key") || text.includes("the-management-key") || text.includes('"api_key"'), text)
    }
  })
  cfgTest("deleting a config takes it off every profile and project, and is refused while agents run with it", function* () {
    const [configs, profiles, { sql }] = [yield* AgentConfigs, yield* Profiles, yield* Db]
    const [a, b] = [yield* configs.create({ name: "a" }), yield* configs.create({ name: "b" })]
    const p = yield* profiles.create({ name: "work", claude_config_ids: [a.id, b.id], assistant_config_id: a.id, threads_config_id: b.id })
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, claude_config_ids)
      VALUES ('pa', ${p.id}, 'pa', 'PA', '/x', '/s', '/w', '', ${yield* json([a.id])}), ('pb', ${p.id}, 'pb', 'PB', '/x', '/s', '/w', '', ${yield* json([a.id, b.id])})`.pipe(
      Effect.orDie,
    )
    const running = yield* insertTask(p.id, { claude_config_id: a.id, running: 1 })
    is((yield* Effect.flip(configs.delete(a.id)))._tag, "Conflict")
    yield* sql`DELETE FROM tasks WHERE id = ${running}`.pipe(Effect.orDie)
    const watch = yield* (yield* Events).watch(undefined)
    yield* configs.delete(a.id)
    const after = yield* profiles.get(p.id)
    const projects = yield* sql<{ readonly id: string; readonly ids: string | null }>`SELECT id, claude_config_ids AS ids FROM projects ORDER BY id`.pipe(
      Effect.orDie,
    )
    const [event] = yield* watch.live.pipe(Stream.take(1), Stream.runCollect)
    eq(after.claude_config_ids, [b.id])
    eq([after.assistant_config_id, after.threads_config_id], [null, b.id])
    eq(Object.fromEntries(projects.map((r) => [r.id, r.ids])), { pa: null, pb: yield* json([b.id]) })
    eq(event?.type === "profiles_changed" ? event.configs.map((c) => c.name) : null, ["b"])
    is((yield* Effect.flip(configs.delete(a.id)))._tag, "AgentConfigNotFound")
  })
  cfgTest("won't change the agent of a config that threads have conversations in", function* () {
    const configs = yield* AgentConfigs
    const cfg = yield* configs.create({ name: "c" })
    const p = yield* (yield* Profiles).create({ name: "work", claude_config_ids: [cfg.id] })
    yield* insertTask(p.id, { claude_config_id: cfg.id, session_id: "s" })
    const upd = (patch: AgentConfigPatch) => configs.update(cfg.id, patch)
    eq(
      [yield* reason(upd({ agent: "codex" })), (yield* upd({ agent: "claude", name: "d" })).name, yield* reason(upd({ agent: "acp" }))],
      ["has_session", "d", "has_session"],
    )
  })
  cfgTest("keeps an ACP config's command line, blank as the default, and refuses one for Claude Code and Codex", function* () {
    const configs = yield* AgentConfigs
    const acp = yield* configs.create({ name: "gemini", agent: "acp", config_dir: " ~/.gemini-work ", command: "  agy   acp " })
    const upd = (p: AgentConfigPatch) => configs.update(acp.id, p)
    eq([acp.agent, acp.command, acp.config_dir, acp.api_url, acp.settings_api_url], ["acp", "agy   acp", "~/.gemini-work", null, null])
    is((yield* configs.create({ name: "d", agent: "acp", command: " " })).command, null)
    eq(
      [(yield* upd({ command: "my-agent --acp" })).command, (yield* upd({ name: "g" })).command, (yield* upd({ command: "" })).command],
      ["my-agent --acp", "my-agent --acp", null],
    )
    for (const agent of ["claude", "codex"] as const) {
      is(yield* reason(configs.create({ name: "x", agent, command: "agy acp" })), "a command line is for ACP agent configs")
      is((yield* configs.create({ name: "x", agent, command: " " })).command, null)
    }
    is(yield* reason(configs.create({ name: "x", agent: "acp", api_url: "http://x:1" })), "a proxy is for Claude Code configs")
    is(yield* reason(upd({ api_url: "http://x:1" })), "a proxy is for Claude Code configs; clear api_url first")
    yield* upd({ command: "agy acp" })
    is(yield* reason(upd({ agent: "codex", command: "agy" })), "a command line is for ACP agent configs")
    const codex = yield* upd({ agent: "codex" })
    const claude = yield* configs.create({ name: "c", api_url: "http://x:1" })
    eq([codex.agent, codex.command, yield* reason(upd({ command: "agy" }))], ["codex", null, "a command line is for ACP agent configs"])
    is(yield* reason(configs.update(claude.id, { agent: "acp" })), "a proxy is for Claude Code configs; clear api_url first")
  })
})
