import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import * as G from "./googleText.ts"
import { CLIENT, eq, json } from "./tests/helpers.ts"

const b64 = (t: string) => Buffer.from(t).toString("base64url")
export const idToken = (email: string): string => `${b64('{"alg":"RS256"}')}.${b64(json({ email, sub: "1" }))}.sig`

describe("google text", () => {
  it("credentials files are named as workspace-mcp names them", () => {
    eq(["sam@example.com", "sam+news@example.com"].map(G.credentialsFile), ["sam@example.com.json", "sam%2Bnews@example.com.json"])
    const accts = ["sam%2Bnews@example.com.json", "sam@example.com.json", "oauth_states.json", "notes.txt", "a%2@b.json"].map(G.accountOf)
    eq(accts, ["sam+news@example.com", "sam@example.com", null, null, "a%2@b"])
  })
  it("the server runs workspace-mcp pinned with Gmail, Calendar and Drive", () => {
    const { type, command, args, env } = G.serverConfig("/home/sam", "sam@example.com")
    eq([type, command], ["stdio", "uvx"])
    eq(args, ["workspace-mcp@2.3.0", "--single-user", "--tools", "gmail", "calendar", "drive", "--tool-tier", "extended"])
    const envs = [env[G.EMAIL_ENV], env[G.CLIENT_SECRET_ENV], env[G.CREDENTIALS_ENV]]
    eq(envs, ["sam@example.com", "/home/sam/.google_workspace_mcp/client_secret.json", "/home/sam/.google_workspace_mcp/credentials"])
    assert.notProperty(G.serverConfig("/home/sam", null).env, G.EMAIL_ENV)
  })
  it("the client file is read as Google Cloud downloads it", () => {
    const c = Result.getOrThrow(G.readClient(CLIENT))
    const got = [c.client_id, c.client_secret, c.web, c.auth_uri, c.token_uri]
    eq(got, ["id.apps.googleusercontent.com", "shh", false, "https://accounts.google.com/o/oauth2/auth", "https://oauth2.googleapis.com/token"])
    const web = Result.getOrThrow(G.readClient('{"web": {"client_id": "w", "client_secret": "s", "token_uri": "http://127.0.0.1:1/token"}}'))
    assert.isTrue(web.web && web.token_uri === "http://127.0.0.1:1/token")
    for (const bad of ["nope", "{}", '{"installed": {"client_id": "x"}}', '{"installed": {"client_secret": "x"}}'])
      assert.isTrue(Result.isFailure(G.readClient(bad)), bad)
  })
  it("the consent URL asks for offline access with PKCE", () => {
    const [base, qs] = G.consentUrl(Result.getOrThrow(G.readClient(CLIENT)), "http://127.0.0.1:8765/", "st", "the-challenge").split("?")
    const q = new URLSearchParams(qs)
    const keys = ["redirect_uri", "access_type", "prompt", "response_type", "state", "code_challenge", "code_challenge_method"]
    eq(
      [base, ...keys.map((k) => q.get(k) ?? "")],
      ["https://accounts.google.com/o/oauth2/auth", "http://127.0.0.1:8765/", "offline", "consent", "code", "st", "the-challenge", "S256"],
    )
    eq((q.get("scope") ?? "").split(" "), G.SCOPES)
  })
  it("only the flow's own redirect is taken", () => {
    eq(G.readCallback("/?state=st&code=4%2Fabc&scope=x", "st"), { kind: "code", code: "4/abc" })
    eq(G.readCallback("/?state=st&error=access_denied", "st"), { kind: "denied", error: "access_denied" })
    for (const target of ["/?state=other&code=abc", "/favicon.ico", "/?code=abc", ""]) eq(G.readCallback(target, "st"), { kind: "other" }, target)
  })
  it("credentials are written as workspace-mcp reads them", () => {
    const c = Result.getOrThrow(G.readClient(CLIENT))
    const now = 1_793_775_600_000
    const scope = "openid https://www.googleapis.com/auth/gmail.readonly"
    const token = { access_token: "at", expires_in: 3599, refresh_token: "rt", scope, id_token: idToken("sam@example.com") }
    const [email, v] = Result.getOrThrow(G.credentialsJson(c, token, now))
    eq(email, "sam@example.com")
    eq(v, {
      token: "at",
      refresh_token: "rt",
      token_uri: "https://oauth2.googleapis.com/token",
      client_id: "id.apps.googleusercontent.com",
      client_secret: "shh",
      scopes: scope.split(" "),
      expiry: "2026-11-04T07:59:59",
    })
    const failed = G.credentialsJson(c, { ...token, refresh_token: null }, now)
    assert.isTrue(Result.isFailure(failed) && failed.failure.includes("no refresh token"))
  })
})
