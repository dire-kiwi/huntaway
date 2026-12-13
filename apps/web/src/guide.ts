export const GUIDE_PAGES = [
  { page: "board", title: "Using the board" },
  { page: "concepts", title: "Concepts" },
  { page: "agents", title: "Agents" },
  { page: "github", title: "Pull requests and checks" },
  { page: "integrations", title: "Asana and automations" },
  { page: "workflows", title: "Workflows" },
  { page: "learning", title: "Learning a project, or anything else" },
  { page: "assistant", title: "The personal assistant" },
  { page: "server", title: "Running a server" },
  { page: "hosts", title: "Hosts" },
  { page: "spaces", title: "Spaces" },
  { page: "browser", title: "A task's browser" },
  { page: "images", title: "Generated images" },
  { page: "desktop", title: "The desktop app and releases" },
  { page: "switching", title: "Switching from the old server" },
  { page: "mobile", title: "Phones" },
] as const

export const REPO_URL = "https://github.com/dire-kiwi/huntaway/blob/main/"
export const isGuidePage = (page: string): boolean => GUIDE_PAGES.some((p) => p.page === page)

export const slug = (text: string): string =>
  text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-")

export function headings(markdown: string): { text: string; id: string }[] {
  const out: { text: string; id: string }[] = []
  let fenced = false
  for (const line of markdown.split("\n")) {
    if (/^\s*(```|~~~)/.test(line)) fenced = !fenced
    const m = !fenced && /^##\s+(.+?)\s*#*\s*$/.exec(line)
    if (!m) continue
    const text = (m[1] ?? "")
      .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/[`*_]/g, "")
      .trim()
    out.push({ text, id: slug(text) })
  }
  return out
}

export type GuideLink = { kind: "page"; page: string; hash?: string } | { kind: "external"; url: string }

function resolve(from: string, path: string): string {
  const parts = path.startsWith("/") ? [] : from.split("/").slice(0, -1)
  for (const part of path.split("/")) {
    if (part === "..") parts.pop()
    else if (part && part !== ".") parts.push(part)
  }
  return parts.join("/")
}

export function guideLink(href: string, page: string): GuideLink {
  if (/^[a-z][a-z0-9+.-]*:/i.test(href)) return { kind: "external", url: href }
  const i = href.indexOf("#")
  const [path, hash] = i < 0 ? [href, undefined] : [href.slice(0, i), href.slice(i + 1) || undefined]
  if (!path) return { kind: "page", page, ...(hash && { hash }) }
  const file = resolve(`docs/guide/${page}.md`, path)
  const m = /^docs\/guide\/([^/]+)\.md$/.exec(file)
  if (m?.[1] !== undefined && isGuidePage(m[1])) return { kind: "page", page: m[1], ...(hash && { hash }) }
  return { kind: "external", url: REPO_URL + file + (hash ? `#${hash}` : "") }
}

export function namedPage(code: string): string | null {
  const m = /^(?:docs\/guide\/)?([a-z]+)\.md$/.exec(code.trim())
  return m?.[1] !== undefined && isGuidePage(m[1]) ? m[1] : null
}

const loaders = import.meta.glob<string>("../../../docs/guide/*.md", { query: "?raw", import: "default" })

export const loadGuidePage = (page: string): Promise<string | null> =>
  isGuidePage(page) ? (loaders[`../../../docs/guide/${page}.md`]?.() ?? Promise.resolve(null)) : Promise.resolve(null)
