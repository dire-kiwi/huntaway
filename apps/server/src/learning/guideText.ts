import { Result } from "effect"
import { ANSWER_FENCE, EDITOR_FENCE, fileRefText, parseEditorFence } from "@huntaway/contracts"
import type { EditorBlock, GuideComment } from "@huntaway/contracts"

// What a guide's pages are read for when they're published (HE-137, docs/plan/16-learning.md, "The guide"): their
// names, their titles, their fences. Pure.

/** The folder of a learning thread's own folder its guide's pages are written in, one `.md` file each. */
export const GUIDE_DIR = "guide"

/** The longest a page reads comfortably, in words (code included): a longer one is published with a warning. */
export const PAGE_WORDS = 2_000

/** The most pages a guide has, and the longest one may be, in characters. */
export const MAX_PAGES = 40
export const PAGE_MAX = 200_000

/** A fenced block of a page: what follows its ticks (`editor`), the rest of that line, the line it starts on (from 1). */
export interface Fence {
  readonly lang: string
  readonly meta: string
  readonly line: number
  readonly body: string
}

const OPEN = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)\s*(.*)$/

/** A page's fenced blocks, in order. One left open runs to the page's end, as Markdown has it. */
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

/** A page without its fenced blocks: its prose. */
const proseOf = (markdown: string): string => {
  const lines = markdown.split("\n")
  const inFence = new Set<number>()
  for (const f of fencesOf(markdown)) {
    const length = f.body === "" ? 0 : f.body.split("\n").length
    for (let n = f.line; n <= f.line + length + 1; n++) inFence.add(n)
  }
  return lines.filter((_, i) => !inFence.has(i + 1)).join("\n")
}

/** A page's title: its first `# heading` outside a fence; null when it has none. */
export const titleOf = (markdown: string): string | null => {
  const m = /^ {0,3}#[ \t]+(.+?)[ \t]*#*[ \t]*$/m.exec(proseOf(markdown))
  const title = m?.[1]?.trim() ?? ""
  return title === "" ? null : title
}

/** How many words a page has, its code included. */
export const wordsIn = (markdown: string): number => markdown.split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w)).length

const SEGMENT = /^[A-Za-z0-9][A-Za-z0-9._-]*$/

/** A page's path from its file under the guide's folder (`ideas/charts.md` → `ideas/charts`); null for one that is no page. */
export const pagePathOf = (file: string): string | null => {
  if (!file.endsWith(".md")) return null
  const path = file.slice(0, -".md".length)
  return path.split("/").every((part) => SEGMENT.test(part)) ? path : null
}

/**
 * The guide's pages in reading order: as `given` lists them (each must be there; those it leaves out aren't
 * published), else `index` first and the rest by name.
 */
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

/** An `editor` fence of a page, read, with the line it's on. */
export interface PageEditor {
  readonly line: number
  readonly block: EditorBlock
}

/** What a page's text says of itself: its editors, what stops it being published, and what to look at again. */
export interface PageCheck {
  readonly editors: ReadonlyArray<PageEditor>
  readonly errors: ReadonlyArray<string>
  readonly warnings: ReadonlyArray<string>
}

/** A page's own checks (its files are the service's to look for). `path` names it in what is said. */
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
  // Docs' components, which a guide had while it was a Docs document: not drawn here.
  const tag = /<\/?(Details|Callout|Tabs|Tab|Steps|Approval)\b/.exec(prose)
  if (tag !== null) warnings.push(`${path}.md has <${tag[1] ?? ""}>, a Docs component, which isn't drawn here: fold an answer with an ${ANSWER_FENCE} fence`)
  const words = wordsIn(markdown)
  if (words > PAGE_WORDS) warnings.push(`${path}.md is ${words} words: a page reads in ten minutes at about 1,500, so think of splitting it`)
  return { editors, errors, warnings }
}

/** A page as a question is looked for in it: its path, its Markdown, and the files its editors are on (`repo:<path>`). */
export interface PageText {
  readonly path: string
  readonly content: string
  readonly files: ReadonlyArray<string>
}

/** Text as a passage is compared: without white space, and without the marks Markdown puts around words. */
const bare = (text: string): string => text.replace(/[\s*_`~]+/g, "")

/**
 * The page a question goes to when its own is taken out of the guide (renamed, merged into another, left out): the one
 * that has its editor's file, or its passage (after the words that came before it, else anywhere), so a page renamed
 * keeps its questions where they were; else the guide's first page, where it's listed with what it was about. Null for
 * a guide with no pages.
 */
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
  const at = exact >= 0 ? exact : texts.findIndex((t) => t.includes(quote))
  return (pages[at] ?? first).path
}
