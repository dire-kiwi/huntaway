import { DateTime, Schema } from "effect"
import type { DesktopShell, ReleaseAsset } from "@huntaway/contracts"
import { compare, parseLoose, parseVersion, sameVersion } from "./semver.ts"
import type { Semver } from "./semver.ts"

export const GhAsset = Schema.Struct({
  name: Schema.String,
  browser_download_url: Schema.String,
  size: Schema.optional(Schema.Finite),
  digest: Schema.optional(Schema.NullOr(Schema.String)),
})
export interface GhAsset extends Schema.Schema.Type<typeof GhAsset> {}

export const GhRelease = Schema.Struct({
  tag_name: Schema.String,
  draft: Schema.optional(Schema.NullOr(Schema.Boolean)),
  prerelease: Schema.optional(Schema.NullOr(Schema.Boolean)),
  published_at: Schema.optional(Schema.NullOr(Schema.String)),
  body: Schema.optional(Schema.NullOr(Schema.String)),
  html_url: Schema.optional(Schema.NullOr(Schema.String)),
  assets: Schema.optional(Schema.NullOr(Schema.Array(GhAsset))),
})
export interface GhRelease extends Schema.Schema.Type<typeof GhRelease> {}

export const GhReleases = Schema.fromJsonString(Schema.Array(GhRelease))
export const Manifest = Schema.fromJsonString(Schema.Struct({ shell: Schema.String }))
export const GhMessage = Schema.fromJsonString(Schema.Struct({ message: Schema.String }))

export const sha256Of = (a: GhAsset): string | null => {
  const hex = a.digest?.startsWith("sha256:") ? a.digest.slice(7) : null
  return hex !== null && /^[0-9a-fA-F]{64}$/.test(hex) ? hex : null
}

export const assetJson = (a: GhAsset): ReleaseAsset => ({ name: a.name, url: a.browser_download_url, size: a.size ?? 0, sha256: sha256Of(a) })
export type Asset = { readonly name: string; readonly url: string; readonly size: number; readonly sha256: string }
export const toAsset = (a: GhAsset): Asset | null => {
  const sha256 = sha256Of(a)
  return sha256 === null ? null : { name: a.name, url: a.browser_download_url, size: a.size ?? 0, sha256 }
}
export const tagVersion = (tag: string) => (tag.startsWith("v") ? tag.slice(1) : tag)

export interface Offer {
  readonly version: Semver
  readonly release: GhRelease
  readonly asset: GhAsset
}
export interface Latest extends Offer {
  readonly manifest: { readonly shell: string } | null
}

export const offered = (releases: ReadonlyArray<GhRelease>, platform: string, pre: boolean, bad: ReadonlyArray<string>): ReadonlyArray<Offer> =>
  releases.flatMap((r): ReadonlyArray<Offer> => {
    if (r.draft || (!pre && r.prerelease)) return []
    const text = tagVersion(r.tag_name)
    const version = parseVersion(text)
    if (version === null || bad.some((b) => sameVersion(b, version))) return []
    const asset = (r.assets ?? []).find((a) => a.name === `huntaway-server-${text}-${platform}.tar.gz` && sha256Of(a) !== null)
    return asset === undefined ? [] : [{ version, release: r, asset }]
  })

export const pick = (releases: ReadonlyArray<GhRelease>, platform: string, pre: boolean, bad: ReadonlyArray<string>): Offer | null =>
  offered(releases, platform, pre, bad).reduce<Offer | null>((best, o) => (best === null || compare(o.version, best.version) >= 0 ? o : best), null)

export const packageName = (kind: string, version: string, platform: string): string | null => {
  if (kind === "pacman") return `huntaway-${version}-${platform}.pacman`
  const at = kind === "appimage" ? platform.indexOf("-") : -1
  if (at < 0) return null
  const arch = platform.slice(at + 1)
  return `huntaway-${version}-${platform.slice(0, at)}-${arch === "x64" ? "x86_64" : arch}.AppImage`
}

export type Desktop = { readonly version: string | null; readonly shell: string | null; readonly install: string | null; readonly platform: string }

export const shellStatus = (desktop: Desktop, latest: Latest | null): DesktopShell | null => {
  if (desktop.version === null && desktop.install === null && desktop.shell === null) return null
  const install = desktop.install ?? "other"
  const at = install.indexOf(":")
  const [kind, path] = at < 0 ? [install, null] : [install.slice(0, at), install.slice(at + 1)]
  const app = desktop.version === null ? null : parseLoose(desktop.version)
  const theirs = latest !== null && (desktop.version === null || (app !== null && compare(latest.version, app) > 0)) ? (latest.manifest?.shell ?? null) : null
  const name = latest === null ? null : packageName(kind, tagVersion(latest.release.tag_name), desktop.platform)
  const pkg = latest === null || name === null ? undefined : (latest.release.assets ?? []).find((a) => a.name === name)
  return {
    version: desktop.version,
    install: kind,
    path,
    outdated: theirs !== null && desktop.shell !== null && theirs !== desktop.shell,
    package: pkg === undefined ? null : assetJson(pkg),
  }
}

const REASONS: Readonly<Record<number, string>> = {
  400: "Bad Request",
  401: "Unauthorized",
  403: "Forbidden",
  404: "Not Found",
  409: "Conflict",
  410: "Gone",
  422: "Unprocessable Entity",
  429: "Too Many Requests",
  500: "Internal Server Error",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
}
export const statusText = (status: number) => `${status}${REASONS[status] === undefined ? "" : ` ${REASONS[status]}`}`

export const rateLimit = (status: number, headers: Readonly<Record<string, string | undefined>>): { readonly reset: string | null } | null => {
  if ((status !== 403 && status !== 429) || headers["x-ratelimit-remaining"]?.trim() !== "0") return null
  const r = headers["x-ratelimit-reset"]?.trim()
  const seconds = r !== undefined && /^-?\d+$/.test(r) ? Number(r) : Number.NaN
  return { reset: Number.isFinite(seconds) ? DateTime.formatIso(DateTime.makeUnsafe(seconds * 1000)).replace(/\.\d{3}Z$/, "Z") : null }
}
