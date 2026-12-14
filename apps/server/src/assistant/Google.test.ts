import { createServer } from "node:http"
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { assert, layer } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId } from "@huntaway/contracts"
import type { Profile } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { AgentTools } from "../agents/AgentTools.ts"
import { Assistant } from "./Assistant.ts"
import { Google } from "./Google.ts"
import { EMAIL_ENV, PACKAGE, SCOPES, SERVER } from "./googleText.ts"
import { CLIENT, creds, die, eq, googleConfig, googleServerId, inc, is, json, noInc, profile, setGoogleConfig, tag, writeMode } from "./tests/helpers.ts"

const status = (p: Profile) => Effect.flatMap(Google, (g) => g.status(p.id, false))
const tokenEndpoint = Effect.gen(function* () {
  const seen: Array<string> = []
  const server = createServer((req, res) => {
    let body = ""
    req.on("data", (c: Buffer) => (body += c.toString()))
    req.on("end", () => {
      seen.push(body)
      const ok = new URLSearchParams(body).get("refresh_token") === "good"
      res.writeHead(ok ? 200 : 400, { "content-type": "application/json" })
      res.end(ok ? '{"access_token": "at", "expires_in": 3599}' : '{"error": "invalid_grant", "error_description": "Token has been expired or revoked."}')
    })
  })
  yield* Effect.callback<void>((resume) => void server.listen(0, "127.0.0.1", () => resume(Effect.void)))
  yield* Effect.addFinalizer(() => Effect.sync(() => server.close()))
  const a = server.address()
  return { uri: `http://127.0.0.1:${typeof a === "object" && a !== null ? a.port : 0}/token`, seen }
})

layer(TestBoard())("Google", (it) => {
  it.effect("the card says what is missing until Google is connected", () =>
    Effect.gen(function* () {
      const google = yield* Google
      const tools = yield* AgentTools
      const p = yield* profile("personal")
      let v = yield* status(p)
      eq([v.connected, v.server], [false, null])
      inc(v.problem ?? "", "no Google server")
      assert.isTrue((yield* google.line(p.id)).startsWith("not connected: There's no Google server"))
      v = yield* google.setup(p.id)
      const id = yield* googleServerId
      const g = yield* tools.global
      eq(g.mcp_servers.find((s) => s.id === id)?.config["args"], [PACKAGE, "--single-user", "--tools", "gmail", "calendar", "drive", "--tool-tier", "extended"])
      eq([g.profile_switches[p.id]?.[id], v.server?.on], [true, true])
      const dir = mkdtempSync(`${tmpdir()}/huntaway-google-`)
      yield* setGoogleConfig(yield* googleConfig(dir))
      v = yield* google.setup(p.id)
      is((yield* tools.global).mcp_servers.filter((s) => s.name === SERVER).length, 1)
      inc(v.problem ?? "", "no OAuth client")
      yield* die(tools.setSwitch({ scope: "profile", scope_id: p.id, item_id: id, enabled: false }))
      inc((yield* status(p)).problem ?? "", "isn't switched on for this profile")
      yield* die(tools.setSwitch({ scope: "profile", scope_id: p.id, item_id: id, enabled: true }))
      yield* writeMode(`${dir}/client_secret.json`, CLIENT)
      v = yield* status(p)
      inc(v.problem ?? "", "Not signed in to Google yet: run huntaway google-auth --client-secret")
      inc(v.consent_command, `${dir}/client_secret.json`)
      const file = `${dir}/credentials/sam@example.com.json`
      yield* writeMode(file, creds(null, SCOPES))
      inc((yield* status(p)).problem ?? "", "no refresh token")
      yield* writeMode(file, creds("rt", ["openid", "https://www.googleapis.com/auth/calendar"]), 0o644)
      v = yield* status(p)
      eq([v.connected, v.account, yield* google.line(p.id)], [true, "sam@example.com", "connected as sam@example.com"])
      const warnings = json(v.warnings)
      inc(warnings, "chmod 600", "gmail.readonly", "drive.readonly")
      noInc(warnings, "calendar.readonly")
      yield* writeMode(file, creds("rt", SCOPES))
      eq((yield* status(p)).warnings, [])
      yield* writeMode(`${dir}/credentials/kim@example.com.json`, creds("rt", SCOPES))
      inc((yield* status(p)).warnings[0] ?? "", EMAIL_ENV)
      yield* setGoogleConfig(yield* googleConfig(dir, "lee@example.com"))
      inc((yield* status(p)).problem ?? "", "no credentials for lee@example.com")
      yield* setGoogleConfig(yield* googleConfig(dir, "kim@example.com"))
      is((yield* status(p)).account, "kim@example.com")
      yield* setGoogleConfig({ ...(yield* googleConfig(dir)), command: "no-such-uvx-here" })
      inc((yield* status(p)).problem ?? "", "no-such-uvx-here isn't on this host's PATH")
    }),
  )
  it.effect("a check tries the account's refresh token with the token endpoint, and says why it failed", () =>
    Effect.gen(function* () {
      const google = yield* Google
      const p = yield* profile("checked")
      yield* google.setup(p.id)
      const dir = mkdtempSync(`${tmpdir()}/huntaway-google-`)
      yield* setGoogleConfig(yield* googleConfig(dir))
      yield* writeMode(`${dir}/client_secret.json`, CLIENT)
      mkdirSync(`${dir}/credentials`)
      const { uri, seen } = yield* tokenEndpoint
      const file = `${dir}/credentials/sam@example.com.json`
      yield* writeMode(file, creds("good", SCOPES, uri))
      let v = yield* google.status(p.id, true)
      eq([v.connected, v.verified, v.verify_error], [true, true, undefined])
      inc(seen[0] ?? "", "grant_type=refresh_token")
      writeFileSync(file, creds("revoked", SCOPES, uri))
      v = yield* google.status(p.id, true)
      is(v.verified, false)
      inc(v.verify_error ?? "", "Google said 400 (invalid_grant: Token has been expired or revoked.)")
      eq([(yield* google.status(p.id, false)).verified, seen.length], [undefined, 2])
    }).pipe(Effect.scoped),
  )
  it.effect("a profile whose assistant is elsewhere has its Google there", () =>
    Effect.gen(function* () {
      const google = yield* Google
      const sql = yield* SqlClient.SqlClient
      const p = yield* profile("away")
      is(yield* tag(google.status(ProfileId.make("nope"), false)), "NotFound")
      yield* sql`UPDATE profiles SET assistant_host = 'elsewhere' WHERE id = ${p.id}`
      eq([yield* tag(google.status(p.id, false)), yield* tag(google.setup(p.id))], ["Conflict", "Conflict"])
      yield* sql`UPDATE profiles SET assistant_host = NULL WHERE id = ${p.id}`
      yield* (yield* Assistant).get(p.id)
      yield* sql`UPDATE profiles SET assistant_host = 'elsewhere' WHERE id = ${p.id}`
      assert.isFalse((yield* google.status(p.id, false)).connected)
    }),
  )
})
