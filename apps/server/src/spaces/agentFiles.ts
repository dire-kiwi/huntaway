import { Option, Schema } from "effect"
import { isRecord } from "../desktop/cua.ts"

export type HomeFile = { readonly path: string; readonly contents: string; readonly secret: boolean }
const Json = Schema.fromJsonString(Schema.Unknown)
const decodeObject = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown)))
const encode = (v: unknown): string => Option.getOrElse(Schema.encodeOption(Schema.fromJsonString(Schema.Unknown, { space: 2 }))(v), () => "{}")

export const claudeCredentials = (text: string): string | null => {
  const creds = Option.getOrNull(decodeObject(text))
  if (creds === null) return null
  if (!isRecord(creds["claudeAiOauth"])) return encode(creds)
  const { refreshToken: _, ...rest } = creds["claudeAiOauth"]
  return encode({ ...creds, claudeAiOauth: rest })
}
export const codexAuth = (text: string): string | null => {
  const auth = Option.getOrNull(decodeObject(text))
  return auth === null ? null : isRecord(auth["tokens"]) ? encode({ ...auth, tokens: { ...auth["tokens"], refresh_token: "" } }) : encode(auth)
}
export const claudeSettings = (text: string | null, proxyEnv: ReadonlyArray<readonly [string, string]>): string => {
  const { hooks: _h, statusLine: _s, apiKeyHelper: _a, ...settings } = text === null ? {} : (Option.getOrNull(decodeObject(text)) ?? {})
  return encode(
    proxyEnv.length === 0 ? settings : { ...settings, env: { ...(isRecord(settings["env"]) ? settings["env"] : {}), ...Object.fromEntries(proxyEnv) } },
  )
}
export const CLAUDE_STATE = encode({ hasCompletedOnboarding: true, theme: "dark", bypassPermissionsModeAccepted: false })
export const isJson = (text: string): boolean => Option.isSome(Schema.decodeOption(Json)(text))

export const claudeFiles = (read: {
  readonly credentials: string | null
  readonly settings: string | null
  readonly memory: string | null
  readonly proxyEnv: ReadonlyArray<readonly [string, string]>
}): ReadonlyArray<HomeFile> => {
  const creds = read.credentials === null ? null : claudeCredentials(read.credentials)
  return [
    ...(creds === null ? [] : [{ path: ".claude/.credentials.json", contents: creds, secret: true }]),
    { path: ".claude/settings.json", contents: claudeSettings(read.settings, read.proxyEnv), secret: read.proxyEnv.length > 0 },
    ...(read.memory === null ? [] : [{ path: ".claude/CLAUDE.md", contents: read.memory, secret: false }]),
  ]
}
export const codexFiles = (read: { readonly auth: string | null; readonly config: string | null }): ReadonlyArray<HomeFile> => {
  const auth = read.auth === null ? null : codexAuth(read.auth)
  return [
    ...(auth === null ? [] : [{ path: ".codex/auth.json", contents: auth, secret: true }]),
    ...(read.config === null ? [] : [{ path: ".codex/config.toml", contents: read.config, secret: false }]),
  ]
}
