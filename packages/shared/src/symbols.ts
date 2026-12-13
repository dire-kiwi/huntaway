const NAME = "[\\p{L}_$][\\p{L}\\p{N}_$]*"
const NAME_RE = new RegExp(`^${NAME}$`, "u")
const BEFORE = "(?<![\\p{L}\\p{N}_$])"
const AFTER = "(?![\\p{L}\\p{N}_$])"
const WORD_CHAR = /[\p{L}\p{N}_$]/u
const MAX_SYMBOL_LENGTH = 200
const MAX_OUTLINE_LINES = 50_000

const KEYWORDS = new Set(
  (
    "if else elif elsif for foreach while do switch case break continue return yield await async new typeof instanceof " +
    "try catch except finally throw throws raise function class struct enum interface let const var static public private " +
    "protected extends implements import export package namespace this super true false null nil None True False " +
    "undefined void int char float double long short unsigned signed bool sizeof goto"
  ).split(" "),
)

export const isName = (s: string): boolean => s.length > 0 && s.length <= MAX_SYMBOL_LENGTH && NAME_RE.test(s)
export const isSymbolName = (s: string): boolean => isName(s) && !KEYWORDS.has(s)

export function wordAt(line: string, offset: number): { readonly name: string; readonly start: number } | null {
  let start = Math.min(Math.max(offset, 0), line.length)
  let end = start
  while (start > 0 && WORD_CHAR.test(line[start - 1] ?? "")) start--
  while (end < line.length && WORD_CHAR.test(line[end] ?? "")) end++
  const name = line.slice(start, end)
  const member = /(?:\.|::)\s*$/.test(line.slice(0, start))
  return (member ? isName(name) && !/^\d/.test(name) : isSymbolName(name)) ? { name, start } : null
}

const escape = (name: string) => name.replace(/\$/g, "\\$")

export function occurrences(line: string, name: string): Array<number> {
  return [...line.matchAll(new RegExp(`${BEFORE}${escape(name)}${AFTER}`, "gu"))].map((m) => m.index)
}

const LEADS =
  "function\\*?|class|interface|type|enum|namespace|module|struct|trait|union|def|fn|func|fun|object|record|protocol|typealias|" +
  "macro_rules!|defmodule|defp|defmacro|sub|proc|mod|let|const|var|val|#\\s*define"
const MODIFIERS =
  "public|private|protected|internal|static|async|readonly|override|abstract|virtual|final|get|set|export|default|declare|unsafe|extern|inline|pub(?:\\([^)]*\\))?"
const STATEMENTS = "return|new|throw|else|await|yield|case|if|while|for|switch|catch|sizeof|delete|typeof|goto|do|echo|print|not|and|or|in|of"
const C_LIKE = new Set("c h cc cpp cxx hpp hh hxx m mm java cs ino cu".split(" "))
const IMPORT = /^\s*(?:import|from|use|using|#\s*include|require|package|export\s*\{|export\s+\*|export\s+type\s*\{)(?![\p{L}\p{N}_$])/u
const COMMENT = /^\s*(?:\/\/|\/\*|\*|--|;|#(?!\s*define\b))/u

const PATTERNS: ReadonlyArray<{ readonly re: string; readonly ext?: ReadonlySet<string>; readonly outlineTop?: boolean }> = [
  { re: `${BEFORE}(?:${LEADS})\\s+(?:mut\\s+|self\\.)?@N${AFTER}` },
  { re: `^\\s*func\\s*\\([^)]*\\)\\s*@N\\s*[\\[(]` },
  { re: `^\\s*(?:(?:${MODIFIERS})\\s+)*\\*?@N\\s*(?:<[^>]*>)?\\s*\\((?:[^()]|\\([^()]*\\))*\\)\\s*(?::\\s*[^=;{}]+)?\\{\\s*$` },
  { re: `^@N\\s*(?::[^=]*)?[:?]?=(?!=)` },
  { re: `^\\s*(?:(?:${MODIFIERS})\\s+)+@N\\s*[?!]?\\s*[:=]` },
  {
    re: `^\\s*(?!(?:${STATEMENTS})${AFTER})(?:[\\p{L}\\p{N}_$:<>\\[\\],.*&?]+\\s+)+[*&]*(?:[\\p{L}\\p{N}_]+::)*@N\\s*\\([^;]*$`,
    ext: C_LIKE,
    outlineTop: true,
  },
]

const forFile = (path: string) => {
  const name = path.slice(path.lastIndexOf("/") + 1)
  const dot = name.lastIndexOf(".")
  const ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : ""
  return PATTERNS.filter((p) => !p.ext || p.ext.has(ext))
}

export function definesName(line: string, name: string, path: string): boolean {
  if (IMPORT.test(line) || COMMENT.test(line)) return false
  const n = escape(name)
  return forFile(path).some((p) => new RegExp(p.re.replace("@N", n), "u").test(line))
}

interface OutlineEntry {
  readonly name: string
  readonly line: number
  readonly depth: number
}

export function outline(text: string, path: string): Array<OutlineEntry> {
  const lines = text.split("\n")
  if (lines.length > MAX_OUTLINE_LINES) return []
  const patterns = forFile(path).map((p) => ({ outlineTop: p.outlineTop === true, regex: new RegExp(p.re.replace("@N", `(${NAME})`), "u") }))
  const out: Array<OutlineEntry> = []
  lines.forEach((line, i) => {
    if (line.length > 1000 || IMPORT.test(line) || COMMENT.test(line)) return
    const depth = line.length - line.trimStart().length
    for (const p of patterns) {
      if (p.outlineTop && depth > 0) continue
      const name = p.regex.exec(line)?.[1]
      if (name === undefined || !isSymbolName(name)) continue
      if (depth > 0 && /^\s*(?:export\s+)?(?:let|const|var|val)\s/u.test(line)) break
      out.push({ name, line: i + 1, depth })
      break
    }
  })
  return out
}
