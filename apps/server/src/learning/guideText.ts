import { Result } from "effect"
import { ANSWER_FENCE, EDITOR_FENCE, fileRefText, parseEditorFence } from "@huntaway/contracts"
import type { EditorBlock, GuideComment } from "@huntaway/contracts"

export const GUIDE_DIR = "guide"
export const PAGE_WORDS = 2_000
export const MAX_PAGES = 40
export const PAGE_MAX = 200_000

export interface Fence {
  readonly lang: string
  readonly meta: string
  readonly line: number
  readonly body: string
}

const OPEN = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)\s*(.*)$/

export const fencesOf = (markdown: string): ReadonlyArray<Fence> => {
  const fences: Array<Fence> = []
  let open: { readonly marker: string; readonly lang: string; readonly meta: string; readonly line: number; readonly body: Array<string> } | null = null
  for (const [i, line] of markdown.split("\n").entries()) {
    if (open === null) {
      const m = OPEN.exec(line)
      if (m?.[1] !== undefined) open = { marker: m[1], lang: m[2] ?? "", meta: (m[3] ?? "").trim(), line: i + 1, body: [] }
      continue
    }
    const close = /^ {0,3}(`{3,}|~{3,})\s*$/.exec(line)
    if (close?.[1] !== undefined && close[1][0] === open.marker[0] && close[1].length >= open.marker.length) {
      fences.push({ lang: open.lang, meta: open.meta, line: open.line, body: open.body.join("\n") })
      open = null
    } else open.body.push(line)
  }
  if (open !== null) fences.push({ lang: open.lang, meta: open.meta, line: open.line, body: open.body.join("\n") })
  return fences
}

const proseOf = (markdown: string): string => {
  const inFence = new Set<number>()
  for (const f of fencesOf(markdown)) {
    const length = f.body === "" ? 0 : f.body.split("\n").length
    for (let n = f.line; n <= f.line + length + 1; n++) inFence.add(n)
  }
  return markdown
    .split("\n")
    .filter((_, i) => !inFence.has(i + 1))
    .join("\n")
}

export const titleOf = (markdown: string): string | null => {
  const title = /^ {0,3}#[ \t]+(.+?)[ \t]*#*[ \t]*$/m.exec(proseOf(markdown))?.[1]?.trim() ?? ""
  return title === "" ? null : title
}

export const wordsIn = (markdown: string): number => markdown.split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w)).length

const SEGMENT = /^[A-Za-z0-9][A-Za-z0-9._-]*$/
export const pagePathOf = (file: string): string | null => {
  if (!file.endsWith(".md")) return null
  const path = file.slice(0, -3)
  return path.split("/").every((part) => SEGMENT.test(part)) ? path : null
}

export const orderPages = (
  found: ReadonlyArray<string>,
  given: ReadonlyArray<string> | undefined,
): Result.Result<{ readonly pages: ReadonlyArray<string>; readonly left: ReadonlyArray<string> }, string> => {
  if (given === undefined || given.length === 0) {
    const rest = found.filter((p) => p !== "index").toSorted((a, b) => a.localeCompare(b))
    return Result.succeed({ pages: found.includes("index") ? ["index", ...rest] : rest, left: [] })
  }
  const pages: Array<string> = []
  for (const raw of given) {
    const path = raw.trim().replace(/\.md$/, "")
    if (!found.includes(path)) return Result.fail(`pages lists "${raw}", and ${GUIDE_DIR}/${path}.md isn't there (it has ${found.join(", ") || "no pages"})`)
    if (pages.includes(path)) return Result.fail(`pages lists "${path}" twice`)
    pages.push(path)
  }
  return Result.succeed({ pages, left: found.filter((p) => !pages.includes(p)) })
}

export interface PageEditor {
  readonly line: number
  readonly block: EditorBlock
}

export interface PageCheck {
  readonly editors: ReadonlyArray<PageEditor>
  readonly errors: ReadonlyArray<string>
  readonly warnings: ReadonlyArray<string>
}

export const checkPage = (path: string, markdown: string): PageCheck => {
  const errors: Array<string> = []
  const warnings: Array<string> = []
  const editors: Array<PageEditor> = []
  const at = (line: number) => `${path}.md:${line}`
  if (markdown.trim() === "") errors.push(`${path}.md is empty`)
  if (markdown.length > PAGE_MAX) errors.push(`${path}.md is ${markdown.length} characters: a page is ${PAGE_MAX} at most, so split it`)
  for (const fence of fencesOf(markdown)) {
    if (fence.lang === EDITOR_FENCE) {
      const read = parseEditorFence(fence.meta)
      if (Result.isFailure(read)) errors.push(`${at(fence.line)}: ${read.failure}`)
      else {
        editors.push({ line: fence.line, block: read.success })
        if (fence.body.trim() !== "") warnings.push(`${at(fence.line)}: an editor shows its file, so what is written inside its fence isn't shown`)
      }
    } else if (fence.lang === ANSWER_FENCE && fence.body.trim() === "") warnings.push(`${at(fence.line)}: an answer fence with nothing in it`)
  }
  const prose = proseOf(markdown)
  if (titleOf(markdown) === null) warnings.push(`${path}.md has no "# Title" heading: it's listed as "${path}"`)
  const tag = /<\/?(Details|Callout|Tabs|Tab|Steps|Approval)\b/.exec(prose)
  if (tag !== null) warnings.push(`${path}.md has <${tag[1] ?? ""}>, a Docs component, which isn't drawn here: fold an answer with an ${ANSWER_FENCE} fence`)
  const words = wordsIn(markdown)
  if (words > PAGE_WORDS) warnings.push(`${path}.md is ${words} words: a page reads in ten minutes at about 1,500, so think of splitting it`)
  return { editors, errors, warnings }
}

export interface PageText {
  readonly path: string
  readonly content: string
  readonly files: ReadonlyArray<string>
}

const bare = (text: string): string => text.replace(/[\s*_`~]+/g, "")

export const homeOf = (comment: Pick<GuideComment, "quote" | "anchor">, pages: ReadonlyArray<PageText>): string | null => {
  const first = pages[0]
  if (first === undefined) return null
  const file = comment.anchor.file
  if (file !== undefined) return (pages.find((p) => p.files.includes(fileRefText(file))) ?? first).path
  const quote = bare(comment.quote)
  if (quote === "") return first.path
  const before = bare(comment.anchor.before ?? "")
  const texts = pages.map((p) => bare(p.content))
  const exact = before === "" ? -1 : texts.findIndex((t) => t.includes(before + quote))
  return (pages[exact >= 0 ? exact : texts.findIndex((t) => t.includes(quote))] ?? first).path
}
