import * as NodeServices from "@effect/platform-node/NodeServices"
import { SqliteClient } from "@effect/sql-sqlite-node"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, Fiber, FileSystem, Layer, Schema } from "effect"
import { Cipher, Digest, Kdf, SecureRandom } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { SqlClient } from "effect/sql"
import { CallId } from "@huntaway/contracts"
import { fakeAgent, fakeDocker, fakeSpacesd, tempDir, TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { callResult } from "../mcp/jsonrpc.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { Spaces } from "./Spaces.ts"
import { Teleport } from "./Teleport.ts"
import { deriveKey, V10_PASSWORD } from "./teleport/chromiumCrypto.ts"

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const AskedInput = Schema.Struct({
  sites: Schema.Array(Schema.String),
  offered: Schema.Array(Schema.Struct({ site: Schema.String, identity_provider: Schema.Boolean })),
  not_found: Schema.Array(Schema.String),
  profile_label: Schema.String,
})
const b64 = (s: string) => Base64.encode(new TextEncoder().encode(s))
const crypto = Layer.mergeAll(Kdf.layerWebCrypto, Cipher.layerWebCrypto, Digest.layerWebCrypto).pipe(Layer.provideMerge(SecureRandom.layerWebCrypto))

const call = (agent: FakeAgent, tool: string, args: unknown, id: string) =>
  Effect.gen(function* () {
    const result = yield* callResult(yield* (yield* ToolCalls).call({ call_id: CallId.make(id), run: agent.run.id, server: "spaces", tool, args }), "spaces")
    if (!Schema.is(Said)(result)) return assert.fail("not a tool's result")
    return {
      text: result.content
        .filter(Schema.is(TextPart))
        .map((c) => c.text)
        .join("\n"),
      error: result.isError === true,
    }
  })

const chromeProfile = (home: string, cookies: ReadonlyArray<readonly [string, string, string, string?]>) =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const root = `${home}/.config/google-chrome`
      yield* fs.makeDirectory(`${root}/Default`, { recursive: true })
      yield* fs.writeFileString(`${root}/Local State`, '{"profile":{"info_cache":{"Default":{"name":"Me"}}}}')
      const sql = Context.get(yield* Layer.build(SqliteClient.layer({ filename: `${root}/Default/Cookies` })), SqlClient.SqlClient)
      yield* sql`CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT)`
      yield* sql`INSERT INTO meta VALUES ('version', '24')`
      yield* sql`CREATE TABLE cookies (host_key TEXT, top_frame_site_key TEXT NOT NULL DEFAULT '', name TEXT, value TEXT, encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER, samesite INTEGER)`
      const [key, cipher, digest] = [yield* deriveKey(yield* Kdf.Kdf, V10_PASSWORD), yield* Cipher.Cipher, yield* Digest.Digest]
      for (const [host, name, value, topFrame = ""] of cookies) {
        const sum = yield* digest.digest(Digest.sha256, new TextEncoder().encode(host))
        const body = yield* cipher.encrypt(key, Uint8Array.from([...sum, ...new TextEncoder().encode(value)]), { iv: new Uint8Array(16).fill(0x20) })
        yield* sql`INSERT INTO cookies VALUES (${host}, ${topFrame}, ${name}, '', ${Uint8Array.from([0x76, 0x31, 0x30, ...body])}, '/', ${13453171036399180n}, 1, 1, 1)`
      }
    }).pipe(Effect.provide(crypto), Effect.orDie),
  )

describe("space_request_sign_ins", () => {
  it.effect(
    "asks the user itself even in Bypass, offers what the profile holds, sends only what's left ticked",
    () =>
      Effect.gen(function* () {
        const home = yield* tempDir
        yield* chromeProfile(home, [
          [".github.com", "user_session", "gh-secret"],
          [".github.com", "user_session", "gh-partitioned", "https://other.example"],
          ["accounts.google.com", "SID", "g-secret"],
          [".other.com", "pref", "o-value"],
        ])
        const [docker, spacesd] = [yield* fakeDocker, yield* fakeSpacesd]
        yield* docker.setSpacesdPort(spacesd.port)
        yield* Effect.gen(function* () {
          yield* (yield* Spaces).setAgentTools(true)
          const agent = yield* fakeAgent()
          yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ${agent.run.task_id}`
          assert.isFalse((yield* call(agent, "create_space", { name: "Signed" }, "c0")).error)
          const permissions = yield* Permissions
          const args = { space: "Signed", sites: ["github.com", "google.com", "com", "nothere.com"] }

          const denied = yield* Effect.forkChild(call(agent, "space_request_sign_ins", args, "s1"))
          const first = yield* permissions.asking("s1")
          yield* permissions.applyMode(agent.run.task_id)
          const pending = (yield* permissions.pending({ task: agent.run.task_id })).find((p) => p.id === first)
          const input = yield* Schema.decodeUnknownEffect(AskedInput)(pending?.input).pipe(Effect.orDie)
          assert.deepStrictEqual([input.sites, input.not_found, input.profile_label], [["github.com"], ["nothere.com"], "Me"])
          assert.deepStrictEqual(
            input.offered.map((o) => [o.site, o.identity_provider]),
            [
              ["github.com", false],
              ["google.com", true],
            ],
          )
          yield* permissions.answer(first, { decision: "deny" }, "user").pipe(Effect.orDie)
          const no = yield* Fiber.join(denied)
          assert.isTrue(no.error && no.text.includes("No sign-ins were brought") && spacesd.teleports.length === 0, no.text)

          const allowed = yield* Effect.forkChild(call(agent, "space_request_sign_ins", args, "s2"))
          const second = yield* permissions.asking("s2")
          const asked = (yield* permissions.pending({ task: agent.run.task_id })).find((p) => p.id === second)?.input
          const fields = yield* Schema.decodeUnknownEffect(Schema.Record(Schema.String, Schema.Unknown))(asked).pipe(Effect.orDie)
          yield* permissions
            .answer(second, { decision: "allow", input: { ...fields, sites: ["github.com", "google.com", "other.com"] } }, "user")
            .pipe(Effect.orDie)
          const yes = yield* Fiber.join(allowed)
          assert.isTrue(!yes.error && yes.text.includes("github.com, google.com") && spacesd.teleports.length === 1, yes.text)
          const bundle = new TextDecoder("latin1").decode(spacesd.teleports[0]?.bundle)
          assert.isTrue(bundle.startsWith("manifest.json") && bundle.includes(b64("gh-secret")) && bundle.includes(b64("g-secret")))
          assert.isTrue(!bundle.includes(b64("o-value")) && !bundle.includes(b64("gh-partitioned")))
          assert.isTrue((yield* docker.calls).some((c) => c[0] === "exec" && (c.at(-1) ?? "").includes("pkill -TERM -x")))

          const [teleport, space] = [yield* Teleport, (yield* (yield* Spaces).find("Signed")).id]
          const [made] = yield* teleport.imports(space)
          assert.isDefined(made)
          yield* teleport.remove(made?.import_id ?? "")
          assert.deepStrictEqual([spacesd.wiped, (yield* teleport.imports(space)).length], [[made?.import_id], 0])
        }).pipe(Effect.provide(TestBoard({ dockerBin: docker.bin, home, configHome: `${home}/.config` })))
      }).pipe(Effect.provide(NodeServices.layer)),
    30_000,
  )
})
