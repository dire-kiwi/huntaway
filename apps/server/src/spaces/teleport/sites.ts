import { parse } from "tldts"

const PSL = { allowPrivateDomains: true }

export const normalizeHost = (host: string): string => host.trim().replace(/^\./u, "").toLowerCase()

export const siteOf = (host: string): string => {
  const h = normalizeHost(host)
  if (h === "") return ""
  const p = parse(h, PSL)
  return (p.isIp !== true && (p.isIcann === true || p.isPrivate === true) ? p.domain : null) ?? h
}

export const isPublicSuffix = (s: string): boolean => {
  const h = normalizeHost(s)
  const p = parse(h, PSL)
  return p.isIp !== true && p.domain === null && p.publicSuffix === h && (p.isIcann === true || p.isPrivate === true)
}

export const originHost = (origin: string): string => (URL.canParse(origin) ? new URL(origin).hostname.toLowerCase() : "")

const PROVIDER_NAMES = new Set(["google", "gstatic", "microsoft", "microsoftonline", "apple", "okta", "oktapreview", "okta-emea", "auth0"])
const PROVIDER_DOMAINS = new Set(["live.com", "office.com", "icloud.com", "oktacdn.com"])

export const isIdentityProvider = (site: string): boolean => {
  const s = siteOf(site)
  const name = parse(s, PSL).domainWithoutSuffix
  return PROVIDER_DOMAINS.has(s) || (name !== null && PROVIDER_NAMES.has(name))
}

const SIGNED_IN_HINTS = ["session", "sess", "sid", "auth", "token", "login", "logged_in", "secure_", "remember", "oauth", "jwt", "account"]

export const looksSignedIn = (cookieNames: ReadonlyArray<string>): boolean =>
  cookieNames.some((raw) => {
    const name = raw.toLowerCase()
    return name.startsWith("__host-") || name.startsWith("__secure-") || SIGNED_IN_HINTS.some((h) => name.includes(h))
  })
