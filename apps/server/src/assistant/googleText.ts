import { DateTime, Option, Result, Schema } from "effect"
import { Base64Url } from "effect/encoding"
import type { GoogleAccount, GoogleFile, GoogleServer, GoogleStatus } from "@huntaway/contracts"

export const SERVER = "google"
export const PACKAGE = "workspace-mcp@2.3.0"
export const SERVER_ARGS: ReadonlyArray<string> = ["--single-user", "--tools", "gmail", "calendar", "drive", "--tool-tier", "extended"]
export const CLIENT_SECRET_ENV = "GOOGLE_CLIENT_SECRET_PATH"
export const CREDENTIALS_ENV = "WORKSPACE_MCP_CREDENTIALS_DIR"
export const EMAIL_ENV = "USER_GOOGLE_EMAIL"
export const CONSENT_PORT = 8765
export const AUTH_URI = "https://accounts.google.com/o/oauth2/auth"
export const TOKEN_URI = "https://oauth2.googleapis.com/token"

export const SCOPES: ReadonlyArray<string> = [
  "openid",
  "https://www.googleapis.com/auth/userinfo.email",
  "https://www.googleapis.com/auth/userinfo.profile",
  "https://www.googleapis.com/auth/gmail.readonly",
  "https://www.googleapis.com/auth/gmail.send",
  "https://www.googleapis.com/auth/gmail.compose",
  "https://www.googleapis.com/auth/gmail.modify",
  "https://www.googleapis.com/auth/gmail.labels",
  "https://www.googleapis.com/auth/gmail.settings.basic",
  "https://www.googleapis.com/auth/calendar",
  "https://www.googleapis.com/auth/calendar.readonly",
  "https://www.googleapis.com/auth/calendar.events",
  "https://www.googleapis.com/auth/drive",
  "https://www.googleapis.com/auth/drive.readonly",
  "https://www.googleapis.com/auth/drive.file",
]

const NEEDED: ReadonlyArray<readonly [string, ReadonlyArray<string>]> = [
  ["https://www.googleapis.com/auth/gmail.readonly", ["https://www.googleapis.com/auth/gmail.modify", "https://mail.google.com/"]],
  ["https://www.googleapis.com/auth/calendar.readonly", ["https://www.googleapis.com/auth/calendar"]],
  ["https://www.googleapis.com/auth/drive.readonly", ["https://www.googleapis.com/auth/drive"]],
]

export const missingScopes = (scopes: ReadonlyArray<string>): ReadonlyArray<string> =>
  NEEDED.filter(([s, broader]) => !scopes.some((g) => g === s || broader.includes(g))).map(([s]) => s)

export const homeDir = (home: string): string => `${home}/.google_workspace_mcp`
export const defaultClientSecret = (home: string): string => `${homeDir(home)}/client_secret.json`
export const defaultCredentialsDir = (home: string): string => `${homeDir(home)}/credentials`

export const serverConfig = (home: string, email: string | null) => ({
  type: "stdio",
  command: "uvx",
  args: [PACKAGE, ...SERVER_ARGS],
  env: {
    [CLIENT_SECRET_ENV]: defaultClientSecret(home),
    [CREDENTIALS_ENV]: defaultCredentialsDir(home),
    ...(email === null ? {} : { [EMAIL_ENV]: email }),
  } as Record<string, string>,
})

const utf8 = new TextEncoder()
const SAFE = /^[A-Za-z0-9@._-]$/

export const credentialsFile = (email: string): string => {
  let name = ""
  for (const b of utf8.encode(email)) {
    const ch = String.fromCharCode(b)
    name += b < 0x80 && SAFE.test(ch) ? ch : `%${b.toString(16).toUpperCase().padStart(2, "0")}`
  }
  return `${name}.json`
}

export const accountOf = (file: string): string | null => {
  if (!file.endsWith(".json")) return null
  const bytes = utf8.encode(file.slice(0, -5))
  const out: Array<number> = []
  for (let i = 0; i < bytes.length;) {
    const h = bytes[i] === 0x25 && i + 3 <= bytes.length ? String.fromCharCode(bytes[i + 1] ?? 0, bytes[i + 2] ?? 0) : null
    if (h !== null && /^[0-9A-Fa-f]{2}$/.test(h)) {
      out.push(parseInt(h, 16))
      i += 3
    } else {
      out.push(bytes[i] ?? 0)
      i += 1
    }
  }
  const email = Result.try({ try: () => new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(out)), catch: () => null })
  return Result.isSuccess(email) && email.success.includes("@") ? email.success : null
}

const optStr = Schema.optional(Schema.NullOr(Schema.String))

export const CredentialsJson = Schema.Struct({
  token: optStr,
  refresh_token: optStr,
  token_uri: optStr,
  client_id: optStr,
  client_secret: optStr,
  scopes: Schema.optional(Schema.NullOr(Schema.Array(Schema.Unknown))),
  expiry: optStr,
})
export type CredentialsJson = typeof CredentialsJson.Type
export const decodeCredentials = Schema.decodeUnknownOption(Schema.fromJsonString(CredentialsJson))

export interface AccountFile {
  readonly email: string
  readonly file: string
  readonly private: boolean
  readonly credentials: CredentialsJson | null
}

export const accountFrom = (a: AccountFile): GoogleAccount => {
  const scopes = (a.credentials?.scopes ?? []).filter((s): s is string => typeof s === "string")
  return {
    email: a.email,
    file: a.file,
    refresh_token: typeof a.credentials?.refresh_token === "string" && a.credentials.refresh_token !== "",
    private: a.private,
    scopes,
    missing_scopes: missingScopes(scopes),
  }
}

export interface StatusFacts {
  readonly server: GoogleServer | null
  readonly env: Readonly<Record<string, string>>
  readonly clientSecret: GoogleFile
  readonly credentialsDir: string
  readonly accounts: ReadonlyArray<GoogleAccount>
  readonly host: string
}

export const envOf = (env: Readonly<Record<string, string>>, key: string): string | null => {
  const v = env[key]?.trim()
  return v !== undefined && v !== "" ? v : null
}

export const statusOf = (f: StatusFacts): GoogleStatus => {
  const secretInEnv = envOf(f.env, "GOOGLE_OAUTH_CLIENT_ID") !== null && envOf(f.env, "GOOGLE_OAUTH_CLIENT_SECRET") !== null
  const wanted = envOf(f.env, EMAIL_ENV)
  const { accounts, server: s } = f
  const account =
    wanted !== null ? accounts.find((a) => a.email.toLowerCase() === wanted.toLowerCase()) : (accounts.find((a) => a.refresh_token) ?? accounts[0])
  const consent = `huntaway google-auth --client-secret ${f.clientSecret.path}`
  const problem =
    s === null
      ? "There's no Google server on this host yet: add it here."
      : !s.enabled
        ? "The Google server is switched off (Settings → Agent tools)."
        : !s.on
          ? "The Google server isn't switched on for this profile: switch it on here."
          : !s.command_found
            ? `${s.command} isn't on this host's PATH: install uv (https://docs.astral.sh/uv/) for the user the host runs as.`
            : !f.clientSecret.exists && !secretInEnv
              ? `There's no OAuth client at ${f.clientSecret.path}: download your Desktop app client's JSON there.`
              : account === undefined && wanted !== null
                ? `There are no credentials for ${wanted} in ${f.credentialsDir}: sign in with ${consent}.`
                : account === undefined
                  ? `Not signed in to Google yet: run ${consent} on this host (see An assistant host in docs/guide/assistant.md).`
                  : !account.refresh_token
                    ? `${account.email}'s credentials have no refresh token, so they stop working within the hour: sign in again with ${consent}.`
                    : null
  const warnings: Array<string> = []
  if (account !== undefined) {
    if (!account.private) warnings.push(`${account.file} can be read by other users on this host: chmod 600 it.`)
    if (account.missing_scopes.length > 0)
      warnings.push(`${account.email} wasn't given everything the brief reads (${account.missing_scopes.join(", ")}): sign in again and tick every box.`)
  }
  if (f.clientSecret.exists && !f.clientSecret.private) warnings.push(`${f.clientSecret.path} can be read by other users on this host: chmod 600 it.`)
  if (wanted === null && accounts.length > 1)
    warnings.push(`There are credentials for ${accounts.length} accounts: set ${EMAIL_ENV} in the server's env to pick one.`)
  return {
    connected: problem === null,
    account: problem === null && account !== undefined ? account.email : null,
    problem,
    warnings,
    server: s,
    client_secret: f.clientSecret,
    credentials_dir: f.credentialsDir,
    accounts,
    consent_command: consent,
    host: f.host,
    consent_port: CONSENT_PORT,
  }
}

export const statusLine = (st: GoogleStatus): string => (st.connected ? `connected as ${st.account ?? ""}` : `not connected: ${st.problem ?? ""}`)

export interface Client {
  readonly client_id: string
  readonly client_secret: string
  readonly auth_uri: string
  readonly token_uri: string
  readonly web: boolean
}

const ClientFields = Schema.Struct({
  client_id: Schema.optional(Schema.Unknown),
  client_secret: Schema.optional(Schema.Unknown),
  auth_uri: Schema.optional(Schema.Unknown),
  token_uri: Schema.optional(Schema.Unknown),
})
const decodeClientJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))
const decodeClientFile = Schema.decodeUnknownOption(Schema.Union([Schema.Struct({ installed: ClientFields }), Schema.Struct({ web: ClientFields })]))
const field = (v: unknown): string | null => (typeof v === "string" && v.trim() !== "" ? v.trim() : null)

export const readClient = (text: string): Result.Result<Client, string> => {
  const json = decodeClientJson(text)
  if (Option.isNone(json)) return Result.fail("the client secret file isn't JSON")
  const file = decodeClientFile(json.value)
  if (Option.isNone(file)) return Result.fail('the client secret file has no "installed" (Desktop app) or "web" client in it')
  const [c, web] = "installed" in file.value ? [file.value.installed, false] : [file.value.web, true]
  const id = field(c.client_id)
  if (id === null) return Result.fail("the client secret file has no client_id")
  const secret = field(c.client_secret)
  if (secret === null) return Result.fail("the client secret file has no client_secret")
  return Result.succeed({ client_id: id, client_secret: secret, auth_uri: field(c.auth_uri) ?? AUTH_URI, token_uri: field(c.token_uri) ?? TOKEN_URI, web })
}

export const consentUrl = (c: Client, redirect: string, state: string, challenge: string): string =>
  `${c.auth_uri}?${new URLSearchParams([
    ["client_id", c.client_id],
    ["redirect_uri", redirect],
    ["response_type", "code"],
    ["scope", SCOPES.join(" ")],
    ["access_type", "offline"],
    ["prompt", "consent"],
    ["include_granted_scopes", "true"],
    ["state", state],
    ["code_challenge", challenge],
    ["code_challenge_method", "S256"],
  ]).toString()}`

export type Callback = { readonly kind: "code"; readonly code: string } | { readonly kind: "denied"; readonly error: string } | { readonly kind: "other" }

export const readCallback = (target: string, state: string): Callback => {
  const i = target.indexOf("?")
  const [path, query] = i < 0 ? [target, ""] : [target.slice(0, i), target.slice(i + 1)]
  if (path !== "/") return { kind: "other" }
  const q = new URLSearchParams(query)
  if (q.get("state") !== state) return { kind: "other" }
  const code = q.get("code")
  const error = q.get("error")
  return code !== null && code !== "" ? { kind: "code", code } : error !== null ? { kind: "denied", error } : { kind: "other" }
}

const decodePayload = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Struct({ email: Schema.optional(Schema.Unknown) })))

export const idTokenEmail = (idToken: string): string | null => {
  const payload = idToken.split(".")[1]?.replace(/=+$/u, "")
  if (payload === undefined || !/^[A-Za-z0-9_-]*$/.test(payload)) return null
  const bytes = Base64Url.decode(payload)
  if (Result.isFailure(bytes)) return null
  const v = decodePayload(new TextDecoder().decode(bytes.success))
  return Option.isSome(v) && typeof v.value.email === "string" ? v.value.email : null
}

export const TokenAnswer = Schema.Struct({
  access_token: optStr,
  refresh_token: optStr,
  id_token: optStr,
  scope: optStr,
  expires_in: Schema.optional(Schema.NullOr(Schema.Finite)),
  error: optStr,
  error_description: optStr,
})
export type TokenAnswer = typeof TokenAnswer.Type

const isoSeconds = (ms: number): string => DateTime.formatIso(DateTime.makeUnsafe(ms)).slice(0, 19)

export const credentialsJson = (c: Client, token: TokenAnswer, now: number): Result.Result<readonly [string, CredentialsJson], string> => {
  const refresh = typeof token.refresh_token === "string" && token.refresh_token !== "" ? token.refresh_token : null
  if (refresh === null)
    return Result.fail("Google gave no refresh token. Remove the app's access at https://myaccount.google.com/permissions and sign in again.")
  const email = typeof token.id_token === "string" ? idTokenEmail(token.id_token) : null
  if (email === null) return Result.fail("Google didn't say which account this is (no email in its ID token)")
  const scopes = typeof token.scope === "string" ? token.scope.split(/\s+/).filter((s) => s !== "") : [...SCOPES]
  const expiry = typeof token.expires_in === "number" && Number.isInteger(token.expires_in) ? isoSeconds(now + token.expires_in * 1000) : null
  return Result.succeed([
    email,
    {
      token: token.access_token ?? null,
      refresh_token: refresh,
      token_uri: c.token_uri,
      client_id: c.client_id,
      client_secret: c.client_secret,
      scopes,
      expiry,
    },
  ])
}

export const tokenError = (status: number, answer: TokenAnswer | null): string => {
  const why = [answer?.error, answer?.error_description].filter((x): x is string => typeof x === "string").join(": ")
  return `Google said ${status}${why === "" ? "" : ` (${why})`}`
}
