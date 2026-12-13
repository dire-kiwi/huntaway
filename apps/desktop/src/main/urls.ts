import { Predicate } from "effect"

export const RETRY_URL = "https://retry.huntaway.invalid/"
export const SKIP_BACKUP_URL = "https://start-without-a-backup.huntaway.invalid/"
export const BROWSER_PERMISSIONS: ReadonlySet<string> = new Set(["clipboard-sanitized-write", "fullscreen"])

const protocolOf = (url: string): string | null => (URL.canParse(url) ? new URL(url).protocol : null)
export const isWebUrl = (url: string): boolean => ["http:", "https:", "mailto:"].includes(protocolOf(url) ?? "")
export const isBrowsable = (url: string): boolean => ["http:", "https:"].includes(protocolOf(url) ?? "")
export const originOf = (url: string): string | null => (URL.canParse(url) ? new URL(url).origin : null)

export const boardUrlPath = (url: string, boardOrigin: string | null): string | null => {
  if (boardOrigin === null || !URL.canParse(url)) return null
  const u = new URL(url)
  if (u.origin !== boardOrigin || u.pathname.startsWith("/api/")) return null
  u.searchParams.delete("token")
  return u.pathname + u.search + u.hash
}

export const windowsToReopen = (saved: unknown): ReadonlyArray<string> => {
  const paths = Predicate.hasProperty(saved, "windows") ? saved.windows : saved
  const list = Array.isArray(paths) ? paths.filter((p): p is string => typeof p === "string" && p.startsWith("/")) : []
  return list.length > 0 ? list : ["/"]
}

export const relaunchHeading = (saved: unknown): string | null =>
  Predicate.hasProperty(saved, "heading") && typeof saved.heading === "string" && saved.heading.trim() !== "" ? saved.heading.slice(0, 200) : null

export const badgeCount = (n: unknown): number => Math.max(0, Math.floor(Number(n)) || 0)
export const paneIsLocal = (file: { readonly serverUrl: string | null }): boolean => file.serverUrl === null
export const paneProxy = (v: unknown): string | null | undefined =>
  v === null ? null : typeof v === "string" && /^socks5:\/\/(?:\[[0-9a-f:.]+\]|[a-z0-9.-]+):\d{1,5}$/iu.test(v) ? v : undefined
