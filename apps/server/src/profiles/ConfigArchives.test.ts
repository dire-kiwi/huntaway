import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { Digest } from "effect/crypto"
import { tempDir, TestBoard } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigs } from "./AgentConfigs.ts"
import { ConfigArchives, decodeArchive, MAX_ARCHIVE } from "./ConfigArchives.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const fsDo = <A, E>(f: (fs: FileSystem.FileSystem) => Effect.Effect<A, E>) => Effect.flatMap(FileSystem.FileSystem, (fs) => f(fs).pipe(Effect.orDie))
const mkdir = (p: string) => fsDo((fs) => fs.makeDirectory(p, { recursive: true }))
const write = (p: string, t: string) => fsDo((fs) => fs.writeFileString(p, t))
const read = (p: string) => fsDo((fs) => fs.readFileString(p))
const exists = (p: string) => fsDo((fs) => fs.exists(p))

const fakeSecurity = (home: string) => String.raw`#!/usr/bin/env bash
items='${home}/keychain'
if [ "$1" = "find-generic-password" ]; then [ -f "$items/$6" ] || exit 44; cat "$items/$6"; echo; exit 0; fi
if [ "$1" = "-i" ]; then
  read -r line
  service=$(printf '%s' "$line" | cut -d'"' -f4)
  data=$(printf '%s' "$line" | cut -d'"' -f6 | sed 's/../\\x&/g')
  printf "$data" > "$items/$service"
fi
exit 0
`

const macBoard = Layer.unwrap(
  Effect.gen(function* () {
    const [home, fs] = [yield* tempDir, yield* FileSystem.FileSystem]
    yield* fs.writeFileString(`${home}/security`, fakeSecurity(home))
    yield* fs.chmod(`${home}/security`, 0o755)
    return TestBoard({ home, platform: "mac-arm64", securityBin: `${home}/security` })
  }).pipe(Effect.orDie),
)

type Env = ConfigArchives | AgentConfigs | ServerConfig | Digest.Digest | FileSystem.FileSystem | Scope.Scope
const live = <A>(
  name: string,
  board: Layer.Layer<Exclude<Env, FileSystem.FileSystem | Scope.Scope>, object, FileSystem.FileSystem | Scope.Scope>,
  f: () => Generator<Effect.Effect<unknown, object | string | void, Env>, A, never>,
) => it.live(name, () => Effect.gen(f).pipe(Effect.provide(board), Effect.scoped, Effect.provide(NodeServices.layer)))

describe("ConfigArchives", () => {
  live("copies a config's login and settings, and nothing else, into another config's folder", TestBoard(), function* () {
    const [archives, configs, dir] = [yield* ConfigArchives, yield* AgentConfigs, yield* tempDir]
    const [from, to] = [`${dir}/from`, `${dir}/to/nested`]
    yield* mkdir(`${from}/skills/s`)
    yield* mkdir(`${from}/projects/p`)
    for (const [f, text] of Object.entries({
      ".credentials.json": "{}",
      "settings.json": "{}",
      "skills/s/SKILL.md": "skill",
      "history.jsonl": "secret history",
      "projects/p/session.jsonl": "a conversation",
    }))
      yield* write(`${from}/${f}`, text)
    const [a, b] = [yield* configs.create({ name: "a", config_dir: from }), yield* configs.create({ name: "b", config_dir: to })]
    const out = yield* archives.exportArchive(a.id)
    eq(out.files, [".credentials.json", "settings.json", "skills"])
    eq([out.bytes > 0, yield* archives.importArchive(b.id, out.archive, false)], [true, { dir: to }])
    eq(
      [
        yield* read(`${to}/skills/s/SKILL.md`),
        yield* exists(`${to}/history.jsonl`),
        yield* exists(`${to}/projects`),
        (yield* fsDo((fs) => fs.stat(to))).mode & 0o777,
      ],
      ["skill", false, false, 0o700],
    )
    const refused = yield* Effect.flip(archives.importArchive(b.id, out.archive, false))
    is(refused._tag, "Conflict")
    has(refused._tag === "Conflict" ? refused.detail : "", "already has a login")
    yield* archives.importArchive(b.id, out.archive, true)
    for (const bad of ["not base64!", "aGVsbG8="]) is((yield* Effect.flip(archives.importArchive(b.id, bad, true)))._tag, "Invalid")
    is((yield* Effect.flip(archives.exportArchive((yield* configs.create({ name: "c", config_dir: `${dir}/empty` })).id)))._tag, "Invalid")

    yield* mkdir(`${dir}/codex`)
    yield* write(`${dir}/codex/auth.json`, "{}")
    yield* write(`${dir}/codex/settings.json`, "{}")
    eq((yield* archives.exportArchive((yield* configs.create({ name: "x", config_dir: `${dir}/codex`, agent: "codex" })).id)).files, ["auth.json"])

    yield* mkdir(`${dir}/gemini/antigravity-acp/tmp`)
    for (const f of ["antigravity-acp/acp_token.json", "antigravity-acp/tmp/x", "settings.json", "history.jsonl"]) yield* write(`${dir}/gemini/${f}`, "{}")
    const acpOut = yield* archives.exportArchive((yield* configs.create({ name: "g", config_dir: `${dir}/gemini`, agent: "acp" })).id)
    eq(acpOut.files, ["antigravity-acp/acp_token.json", "settings.json"])
    const acpTo = yield* configs.create({ name: "g2", config_dir: `${dir}/gemini2`, agent: "acp" })
    yield* archives.importArchive(acpTo.id, acpOut.archive, false)
    eq(
      [yield* exists(`${dir}/gemini2/antigravity-acp/acp_token.json`), (yield* Effect.flip(archives.importArchive(acpTo.id, acpOut.archive, false)))._tag],
      [true, "Conflict"],
    )

    yield* mkdir(`${dir}/big/skills`)
    const noise = new Uint8Array(MAX_ARCHIVE + 1024 * 1024)
    for (let i = 0; i < noise.length; i += 65536) crypto.getRandomValues(noise.subarray(i, i + 65536))
    yield* fsDo((fs) => fs.writeFile(`${dir}/big/skills/noise`, noise))
    yield* write(`${dir}/big/.credentials.json`, "{}")
    const tooBig = yield* Effect.flip(archives.exportArchive((yield* configs.create({ name: "big", config_dir: `${dir}/big` })).id))
    is(tooBig._tag, "Invalid")
    has(tooBig._tag === "Invalid" ? tooBig.reason : "", "more than")
  })
  live("on a Mac, copies a Claude login out of the keychain and into it, and tells a terminal's claude whose it is", macBoard, function* () {
    const [archives, configs, { home }, digest] = [yield* ConfigArchives, yield* AgentConfigs, yield* ServerConfig, yield* Digest.Digest]
    const item = (dir: string | null) =>
      dir === null
        ? Effect.succeed(`${home}/keychain/Claude Code-credentials`)
        : Effect.map(digest.digestHex(Digest.sha256, new TextEncoder().encode(dir)), (h) => `${home}/keychain/Claude Code-credentials-${h.slice(0, 8)}`)
    const login = `{"claudeAiOauth":{"accessToken":"new"}}`
    yield* mkdir(`${home}/keychain`)
    yield* mkdir(`${home}/.claude-work`)
    yield* write(yield* item(`${home}/.claude-work`), login)
    yield* write(`${home}/.claude-work/.claude.json`, `{"oauthAccount":{"emailAddress":"me@work"},"hasCompletedOnboarding":true,"projects":{"w":1}}`)
    yield* write(`${home}/.claude-work/settings.json`, "{}")
    const out = yield* archives.exportArchive((yield* configs.create({ name: "work", config_dir: "~/.claude-work" })).id)
    eq(out.files, [".credentials.json", ".claude.json", "settings.json"])
    yield* write(yield* item(null), `{"claudeAiOauth":{"accessToken":"old"}}`)
    yield* write(`${home}/.claude.json`, `{"oauthAccount":{"emailAddress":"old@home"},"projects":{"mine":1}}`)
    const main = yield* configs.create({ name: "main", config_dir: "~/.claude" })
    is((yield* Effect.flip(archives.importArchive(main.id, out.archive, false)))._tag, "Conflict")
    yield* archives.importArchive(main.id, out.archive, true)
    eq([yield* read(yield* item(null)), yield* read(yield* item(`${home}/.claude`)), yield* exists(`${home}/.claude/.credentials.json`)], [login, login, false])
    has(yield* read(`${home}/.claude/.claude.json`), "me@work")
    const terminal = yield* read(`${home}/.claude.json`)
    for (const s of [`"emailAddress":"me@work"`, `"hasCompletedOnboarding":true`, `"mine":1`]) has(terminal, s)
    assert.notInclude(terminal, `"w":1`)
    const other = yield* configs.create({ name: "other", config_dir: `${home}/other` })
    yield* archives.importArchive(other.id, out.archive, false)
    eq([yield* read(yield* item(`${home}/other`)), yield* read(`${home}/.claude.json`)], [login, terminal])
    yield* write(`${home}/security`, "#!/bin/sh\nexit 44\n")
    const locked = yield* Effect.flip(archives.importArchive(other.id, out.archive, true))
    is(locked._tag, "ArchiveUnavailable")
    has(locked._tag === "ArchiveUnavailable" ? locked.reason : "", "keychain")
  })
  it("takes standard base64 with its padding only", () => {
    is(decodeArchive("aGk=")._tag, "Success")
    for (const bad of ["aGk", "a-k=", "aGk=="]) is(decodeArchive(bad)._tag, "Failure", bad)
  })
})
