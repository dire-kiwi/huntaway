import { Option, Schema } from "effect"
import type { TeleportSite } from "@huntaway/contracts"
import { isPublicSuffix, normalizeHost, siteOf } from "./sites.ts"

export const REQUEST_TOOL = "mcp__spaces__space_request_sign_ins"
export type Candidate = {
  readonly browser: string
  readonly browserLabel: string
  readonly profile: string
  readonly profileLabel: string
  readonly sites: ReadonlyArray<TeleportSite>
}
export const checkSites = (sites: ReadonlyArray<string>): { readonly valid: ReadonlyArray<string>; readonly invalid: ReadonlyArray<string> } => {
  const valid: Array<string> = []
  const invalid: Array<string> = []
  for (const raw of sites) {
    const s = normalizeHost(raw)
    if (s === "") continue
    if (siteOf(s) !== s || isPublicSuffix(s)) invalid.push(raw.trim())
    else if (!valid.includes(s)) valid.push(s)
  }
  return { valid, invalid }
}
export const pickProfile = (candidates: ReadonlyArray<Candidate>, wanted: ReadonlyArray<string>): Candidate | null => {
  let best: { readonly c: Candidate; readonly n: number; readonly cookies: number } | null = null
  for (const c of candidates) {
    const held = c.sites.filter((s) => wanted.includes(s.site))
    const cookies = held.reduce((a, s) => a + s.cookie_count, 0)
    if (held.length > 0 && (best === null || held.length > best.n || (held.length === best.n && cookies > best.cookies))) best = { c, n: held.length, cookies }
  }
  return best?.c ?? null
}
export const askInput = (space: { readonly id: string; readonly name: string }, c: Candidate, wanted: ReadonlyArray<string>) => {
  const offered = c.sites.filter((s) => wanted.includes(s.site))
  return {
    space: space.id,
    space_name: space.name,
    browser: c.browser,
    browser_label: c.browserLabel,
    profile: c.profile,
    profile_label: c.profileLabel,
    sites: offered.filter((s) => !s.identity_provider).map((s) => s.site),
    offered: offered.map(({ site, cookie_count, storage_count, identity_provider }) => ({ site, cookie_count, storage_count, identity_provider })),
    not_found: wanted.filter((w) => !offered.some((s) => s.site === w)),
  }
}
const decodeApproved = Schema.decodeUnknownOption(Schema.Struct({ sites: Schema.Array(Schema.String) }))
export const approvedSites = (input: unknown, offered: ReadonlyArray<string>): ReadonlyArray<string> =>
  Option.match(decodeApproved(input), { onNone: () => [], onSome: (a) => [...new Set(a.sites.map(normalizeHost))].filter((s) => offered.includes(s)) })
