// Tokens typed in a new task's description that set its options (IA-220): `/plan` its type, `in:IA` where it goes
// (`@IA` until HA-303, which gave `@` to references to projects and tasks, see refCompletion.ts),
// `!sonnet` its model, `^high` its effort, `#IA-212` a task it depends on and `from:IA-12` what its worktree starts from
// (HA-55: another task, a branch, a pull request or a commit), `into:IA-12` the task it merges into (HA-295), and
// `/output-style Explanatory` the output style of its Claude agent (HE-124), a slash command and its name as the
// composer has it (a name the dialog doesn't know only in quotes, `/output-style "Terse"`, or a plugin's, see styleVocab).
//
// A token is its prefix at the start of a word, with the value right after it, so `# Heading` isn't one. Only values
// the dialog knows count (`in:someone` and `#123` stay text), and nothing in a code span or fenced code block is a token.

import type { Nodes } from "mdast"
import { fromMarkdown } from "mdast-util-from-markdown"

/** `/output-style` and the space after it, as one prefix: its value is the style's name. */
export const STYLE_PREFIX = "/output-style "
/** The `/` word that starts `/output-style`. */
export const STYLE_WORD = "output-style"

/** A style's name as the token has it bare: letters, digits, `.`, `-`, `_` and a plugin's `:` (`my-plugin:Pirate`). */
const BARE_STYLE = /^[\w.:-]*\w$/
/** Whether the token can hold a style's name: bare, or in double quotes (`"Code Review"`), which can't hold a quote. */
export const holdsStyle = (name: string) => name !== "" && !/["\n]/.test(name)
/**
 * The style names `/output-style` takes: those the dialog knows (Claude Code's built-in ones, the project's or
 * profile's), and those written as a deliberate choice: in quotes (a user's or project's own style, `"Terse"`), or a
 * plugin's (`my-plugin:Pirate`). Any other word after it (`Make /output-style work in Codex`) isn't one, so stays text.
 */
export const styleVocab = (tokens: readonly Token[], known: readonly string[]): string[] => [
  ...known,
  ...tokens.filter((t) => t.prefix === STYLE_PREFIX && (t.quoted || t.word.includes(":"))).map((t) => t.word),
]
/** A style's name as it's written after `/output-style`: in double quotes unless it's a bare one. */
export const styleText = (name: string) => (BARE_STYLE.test(name) ? name : `"${name}"`)

export const TOKEN_PREFIXES = ["/", "in:", "!", "^", "#", "from:", "into:", STYLE_PREFIX] as const
export type TokenPrefix = (typeof TOKEN_PREFIXES)[number]

/** The prefix a match found, as one of TOKEN_PREFIXES (the regexes below only match those). */
const prefixOf = (s: string | undefined): TokenPrefix => (s?.startsWith("/output-style") ? STYLE_PREFIX : (TOKEN_PREFIXES.find((p) => p === s) ?? "/"))

export interface Token {
  prefix: TokenPrefix
  /** What follows the prefix, as typed. */
  word: string
  /** Where it is in the text, the prefix included. */
  start: number
  end: number
  /** The value it's known as (as the vocabulary has it), when it's one. */
  value?: string | undefined
  /** A style's name written in double quotes (`/output-style "Terse"`). */
  quoted?: boolean | undefined
}

/** The values each prefix knows, matched without regard to case. */
export type Vocab = Partial<Record<TokenPrefix, readonly string[]>>

// A value ends in a letter or digit, so a full stop or a dash after it isn't part of it; and isn't followed by a path,
// another prefix or a bracket (`/home/me`, `#IA/x` and `!claude-opus-5-5[1m]` aren't tokens).
const TOKEN = /(?<=^|\s)([/!^#])([\w.-]*\w)(?![\w/@#^[-])/g
// `from:` takes a branch (`feature/x`), a pull request (`#12`, or its URL) too, up to a space or what ends a sentence.
const FROM = /(?<=^|\s)(from:)([^\s`'"<>()]*[^\s`'"<>().,;:!?])/g
// `in:` takes a place's word (a project's key, `group` or `none`), and `into:` a task's key, as `#` does.
const INTO = /(?<=^|\s)(into:|in:)([\w.-]*\w)(?![\w/@#^[-])/g
// `/output-style`, spaces or tabs, and a style's name, bare or in double quotes: one token, with no other token in it
// (its `/output-style` isn't a `/` word of its own). A name isn't `in:`, `into:` or `from:` and what follows, which
// are tokens of their own.
const STYLE = /(?<=^|\s)(\/output-style[ \t]+)(?!(?:in|into|from):)("[^"\n]+"|[\w.:-]*\w)(?![\w/@#^[:"-])/g
/** Where the style token starting at `at` ends, if it's one there (as findTokens reads it), else -1. */
const closedStyleEnd = (text: string, at: number): number => {
  const sticky = new RegExp(STYLE.source, "y")
  sticky.lastIndex = at
  const m = sticky.exec(text)
  return m ? m.index + m[0].length : -1
}
/** A style's name as written, without its quotes. */
const unquote = (s: string) => (s.startsWith('"') ? s.slice(1, s.endsWith('"') ? -1 : undefined) : s)

let parsed: { text: string; ranges: [number, number][] } | null = null

/**
 * The code in markdown (code spans, and fenced or indented code blocks, in lists and quotes too), as [start, end)
 * ranges in order. Parsed as the board's markdown is, and kept for the text last asked about, as it's asked for
 * again on each keystroke.
 */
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

/** Everything in the text that could be a token, outside code, before it's looked up. */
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

/** A project `in:` can name, by its key, and its host's and profile's names to tell it from another with the same key. */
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

/**
 * The word `in:` takes for each place, in order: its key; or, when another place has the same key (on another host or
 * profile) or it's one of `reserved` (`none`, `group`), its key, a dot and its host's name, or its profile's if that's
 * what tells them apart (`IA.laptop`). Keys are letters and digits, so a word with a dot is never a key.
 */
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
  // Still the same (two projects keyed alike in one profile's past and present): numbered.
  return words.map((w, i) => (words.some((x, j) => j !== i && same(x, w)) ? `${w}.${i + 1}` : w))
}

/** The value `word` is in `values`, by any case. */
export const lookup = (values: readonly string[] | undefined, word: string) => values?.find((v) => v.toLowerCase() === word.toLowerCase())

/** The tokens with their values from `vocab`; those it doesn't know are left without one. */
export const resolveTokens = (tokens: Token[], vocab: Vocab): Token[] =>
  tokens.map((token) => {
    const { value: _value, ...t } = token
    const value = lookup(vocab[t.prefix], t.word)
    return value === undefined ? t : { ...t, value }
  })

/** The value the last known token with `prefix` sets (a later one wins). */
export const lastValue = (tokens: Token[], prefix: TokenPrefix) => tokens.findLast((t) => t.prefix === prefix && t.value !== undefined)?.value

/** Every value tokens with `prefix` set, once each, in order (for `#`, which can be given more than once). */
export const allValues = (tokens: Token[], prefix: TokenPrefix) => [
  ...new Set(tokens.flatMap((t) => (t.prefix === prefix && t.value !== undefined ? [t.value] : []))),
]

/**
 * The text without `tokens`, tidied: a token takes a space next to it along, a line left with nothing but tokens goes
 * (with a blank line next to it, if that leaves two), and blank lines and spaces at the start and end go. Text
 * without tokens to remove comes back as it is.
 */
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
    // Between two blank lines (or at the start, before one), the blank line after it goes too.
    const next = lines[i + 1]
    if ((blank(kept.at(-1)) || !kept.length) && blank(next) && !next?.emptied) i++
  }
  return kept
    .map((l) => l.text)
    .join("\n")
    .replace(/^(?:[ \t]*\n)+/, "")
    .trimEnd()
}

/** The text without its known tokens, as its agent is given it. */
export const stripTokens = (text: string, tokens: Token[]) =>
  removeTokens(
    text,
    tokens.filter((t) => t.value !== undefined),
  )

/** A token being typed at the caret: its prefix, what's typed of its value so far, and the word it's in. */
export interface Completion {
  prefix: TokenPrefix
  query: string
  start: number
  end: number
}

/** The token the caret is in, to suggest values for, unless it's in code. */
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
  // The rest of the word being typed, which a pick replaces too. For a style, only of a name being typed (not a word
  // after `/output-style ` with nothing typed yet), and in quotes only when the token, read from its start, is a
  // quoted name that ends at or after the caret: a quote further on that doesn't end a name (`Fix the "Save" button`)
  // doesn't, and without one the pick ends at the caret, so the text after it stays.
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

/**
 * Puts `prefix` and `value` in place of the word being completed, with a space after, and where the caret goes. A
 * style's name that isn't bare goes in quotes.
 */
export function insertCompletion(text: string, at: { start: number; end: number }, prefix: TokenPrefix, value: string): { text: string; caret: number } {
  const token = prefix + (prefix === STYLE_PREFIX ? styleText(value) : value)
  const after = text.slice(at.end)
  return { text: text.slice(0, at.start) + token + (after.startsWith(" ") ? "" : " ") + after, caret: at.start + token.length + 1 }
}
