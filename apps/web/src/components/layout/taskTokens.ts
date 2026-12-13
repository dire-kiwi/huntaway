import type { Nodes } from "mdast"
import { fromMarkdown } from "mdast-util-from-markdown"

export const STYLE_PREFIX = "/output-style "
export const STYLE_WORD = "output-style"
const BARE_STYLE = /^[\w.:-]*\w$/
export const holdsStyle = (name: string) => name !== "" && !/["\n]/.test(name)
export const styleVocab = (tokens: readonly Token[], known: readonly string[]): string[] => [
  ...known,
  ...tokens.filter((t) => t.prefix === STYLE_PREFIX && (t.quoted || t.word.includes(":"))).map((t) => t.word),
]
export const styleText = (name: string) => (BARE_STYLE.test(name) ? name : `"${name}"`)

export const TOKEN_PREFIXES = ["/", "in:", "!", "^", "#", "from:", "into:", STYLE_PREFIX] as const
export type TokenPrefix = (typeof TOKEN_PREFIXES)[number]
const prefixOf = (s: string | undefined): TokenPrefix => (s?.startsWith("/output-style") ? STYLE_PREFIX : (TOKEN_PREFIXES.find((p) => p === s) ?? "/"))

export interface Token {
  prefix: TokenPrefix
  word: string
  start: number
  end: number
  value?: string | undefined
  quoted?: boolean | undefined
}
export type Vocab = Partial<Record<TokenPrefix, readonly string[]>>

const TOKEN = /(?<=^|\s)([/!^#])([\w.-]*\w)(?![\w/@#^[-])/g
const FROM = /(?<=^|\s)(from:)([^\s`'"<>()]*[^\s`'"<>().,;:!?])/g
const INTO = /(?<=^|\s)(into:|in:)([\w.-]*\w)(?![\w/@#^[-])/g
const STYLE = /(?<=^|\s)(\/output-style[ \t]+)(?!(?:in|into|from):)("[^"\n]+"|[\w.:-]*\w)(?![\w/@#^[:"-])/g

const closedStyleEnd = (text: string, at: number): number => {
  const sticky = new RegExp(STYLE.source, "y")
  sticky.lastIndex = at
  const m = sticky.exec(text)
  return m ? m.index + m[0].length : -1
}
const unquote = (s: string) => (s.startsWith('"') ? s.slice(1, s.endsWith('"') ? -1 : undefined) : s)

let parsed: { text: string; ranges: [number, number][] } | null = null

export function codeRanges(text: string): [number, number][] {
  if (parsed?.text === text) return parsed.ranges
  const ranges: [number, number][] = []
  const visit = (node: Nodes) => {
    if ((node.type === "code" || node.type === "inlineCode") && node.position) ranges.push([node.position.start.offset ?? 0, node.position.end.offset ?? 0])
    else if ("children" in node) node.children.forEach(visit)
  }
  visit(fromMarkdown(text))
  parsed = { text, ranges }
  return ranges
}

const inRanges = (at: number, ranges: [number, number][]) => ranges.some(([s, e]) => at >= s && at < e)

export function findTokens(text: string): Token[] {
  const code = codeRanges(text)
  const styles = [...text.matchAll(STYLE)]
  const styled = styles.map((m): [number, number] => [m.index, m.index + m[0].length])
  const others = [...text.matchAll(TOKEN), ...text.matchAll(FROM), ...text.matchAll(INTO)].filter((m) => !inRanges(m.index, styled))
  return [...others, ...styles]
    .filter((m) => !inRanges(m.index, code))
    .toSorted((a, b) => a.index - b.index)
    .map((m) => {
      const prefix = prefixOf(m[1])
      const word = m[2] ?? ""
      const quoted = prefix === STYLE_PREFIX && word.startsWith('"')
      const token: Token = { prefix, word: quoted ? unquote(word) : word, start: m.index, end: m.index + m[0].length }
      if (quoted) token.quoted = true
      return token
    })
}

export interface Place {
  key: string
  host: string
  profile: string
}

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "") || "x"
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

export function placeWords(places: Place[], reserved: readonly string[]): string[] {
  const words = places.map((p) => {
    const others = places.filter((o) => o !== p && same(o.key, p.key))
    if (!others.length && !reserved.some((r) => same(r, p.key))) return p.key
    const host = slug(p.host)
    const profile = slug(p.profile)
    if (others.every((o) => slug(o.host) !== host)) return `${p.key}.${host}`
    if (others.every((o) => slug(o.profile) !== profile)) return `${p.key}.${profile}`
    return `${p.key}.${host}.${profile}`
  })
  return words.map((w, i) => (words.some((x, j) => j !== i && same(x, w)) ? `${w}.${i + 1}` : w))
}

export const lookup = (values: readonly string[] | undefined, word: string) => values?.find((v) => v.toLowerCase() === word.toLowerCase())

export const resolveTokens = (tokens: Token[], vocab: Vocab): Token[] =>
  tokens.map(({ value: _v, ...t }) => {
    const value = lookup(vocab[t.prefix], t.word)
    return value === undefined ? t : { ...t, value }
  })

export const lastValue = (tokens: Token[], prefix: TokenPrefix) => tokens.findLast((t) => t.prefix === prefix && t.value !== undefined)?.value
export const allValues = (tokens: Token[], prefix: TokenPrefix) => [
  ...new Set(tokens.flatMap((t) => (t.prefix === prefix && t.value !== undefined ? [t.value] : []))),
]

const blank = (l?: { text: string }) => !!l && !l.text.trim()

export function removeTokens(text: string, tokens: Token[]): string {
  if (!tokens.length) return text
  const lines: { text: string; emptied: boolean }[] = []
  let at = 0
  for (const line of text.split("\n")) {
    const end = at + line.length
    const mine = tokens.filter((t) => t.start >= at && t.end <= end).toSorted((a, b) => b.start - a.start)
    let out = line
    for (const t of mine) {
      let s = t.start - at
      let e = t.end - at
      if (e < out.length && /[ \t]/.test(out.charAt(e))) e++
      else while (s > 0 && /[ \t]/.test(out.charAt(s - 1))) s--
      out = out.slice(0, s) + out.slice(e)
    }
    lines.push({ text: out, emptied: mine.length > 0 && !out.trim() })
    at = end + 1
  }
  const kept: { text: string }[] = []
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    if (!line) continue
    if (!line.emptied) {
      kept.push(line)
      continue
    }
    const next = lines[i + 1]
    if ((blank(kept.at(-1)) || !kept.length) && blank(next) && !next?.emptied) i++
  }
  return kept
    .map((l) => l.text)
    .join("\n")
    .replace(/^(?:[ \t]*\n)+/, "")
    .trimEnd()
}

export const stripTokens = (text: string, tokens: Token[]) =>
  removeTokens(
    text,
    tokens.filter((t) => t.value !== undefined),
  )

export interface Completion {
  prefix: TokenPrefix
  query: string
  start: number
  end: number
}

export function completionAt(text: string, caret: number): Completion | null {
  const before = text.slice(0, caret)
  const m =
    /(?<=^|\s)(from:)(\S*)$/.exec(before) ??
    /(?<=^|\s)(\/output-style[ \t]+)(?!(?:in|into|from):)("[^"\n]*|[\w.:-]*)$/.exec(before) ??
    /(?<=^|\s)([/!^#]|into:|in:)([\w.-]*)$/.exec(before)
  if (!m || inRanges(m.index, codeRanges(text))) return null
  const prefix = prefixOf(m[1])
  const word = m[2] ?? ""
  const quoted = prefix === STYLE_PREFIX && word.startsWith('"')
  const after = text.slice(caret)
  const rest =
    prefix !== STYLE_PREFIX
      ? ((m[1] === "from:" ? /^\S*/ : /^[\w.-]*/).exec(after)?.[0] ?? "")
      : quoted
        ? after.slice(0, Math.max(0, closedStyleEnd(text, m.index) - caret))
        : word === ""
          ? ""
          : (/^[\w.:-]*/.exec(after)?.[0] ?? "")
  return { prefix, query: quoted ? word.slice(1) : word, start: m.index, end: caret + rest.length }
}

export function insertCompletion(text: string, at: { start: number; end: number }, prefix: TokenPrefix, value: string): { text: string; caret: number } {
  const token = prefix + (prefix === STYLE_PREFIX ? styleText(value) : value)
  const after = text.slice(at.end)
  return { text: text.slice(0, at.start) + token + (after.startsWith(" ") ? "" : " ") + after, caret: at.start + token.length + 1 }
}
