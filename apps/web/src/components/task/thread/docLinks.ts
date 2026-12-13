import { parseJson } from "../../ui/json"

export interface DocPath {
  readonly path: string
  readonly slug: string
  readonly version: number | null
}

function docPathIn(pathname: string): DocPath | null {
  for (let i = pathname.indexOf("/docs/"); i >= 0; i = pathname.indexOf("/docs/", i + 1)) {
    const path = pathname.slice(i)
    const [, profile, d, slug, ...rest] = path.split("/").filter(Boolean)
    if (profile === undefined || d !== "d" || !slug) continue
    const version = rest[0] === "-" && rest[1] === "v" && /^[0-9]{1,15}$/.test(rest[2] ?? "") ? Number(rest[2]) : null
    let decoded = slug
    try {
      decoded = decodeURIComponent(slug)
    } catch {
      /* malformed */
    }
    return { path, slug: decoded, version }
  }
  return null
}

export function publishedDocPath(content: string): DocPath | null {
  const parsed = parseJson(content)
  const out: Readonly<Record<string, unknown>> = typeof parsed === "object" && parsed !== null ? Object.fromEntries(Object.entries(parsed)) : {}
  const url = typeof out["version_url"] === "string" ? out["version_url"] : out["url"]
  if (typeof url !== "string") return null
  let pathname: string
  try {
    pathname = new URL(url, "http://board").pathname
  } catch {
    return null
  }
  const doc = docPathIn(pathname)
  return doc && { ...doc, version: doc.version ?? (typeof out["version"] === "number" ? out["version"] : null) }
}

const isBoardOrigin = (u: URL) => u.origin === window.location.origin || u.hostname === "127.0.0.1" || u.hostname === "localhost" || u.hostname === "[::1]"

export function boardDocLink(link: string | undefined): DocPath | null {
  if (!link) return null
  let url: URL
  try {
    url = new URL(link, window.location.origin)
  } catch {
    return null
  }
  if (!/^https?:$/.test(url.protocol) || !isBoardOrigin(url) || !url.pathname.startsWith("/docs/")) return null
  const doc = docPathIn(url.pathname)
  return doc && { ...doc, path: doc.path + url.search + url.hash }
}
