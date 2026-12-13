export type Token =
  | { readonly t: "Word"; readonly w: string }
  | { readonly t: "Control" }
  | { readonly t: "Output" }
  | { readonly t: "Input" }
  | { readonly t: "HereDoc"; readonly body: string }

const isWs = (c: string | undefined) => c !== undefined && c !== "\uFEFF" && /^\s$/u.test(c)
const isAsciiDigit = (c: string | undefined) => c !== undefined && c >= "0" && c <= "9"
const toDigit = (c: string | undefined, radix: number): number | null => {
  const d = c !== undefined && /^[0-9a-zA-Z]$/.test(c) ? Number.parseInt(c, radix) : Number.NaN
  return Number.isNaN(d) ? null : d
}

const SIMPLE_ESCAPES: Readonly<Record<string, number>> = { a: 7, b: 8, e: 27, E: 27, f: 12, n: 10, r: 13, t: 9, v: 11, "\\": 92, "'": 39, '"': 34, "?": 63 }

const ansiCQuoted = (chars: ReadonlyArray<string>, pos: { i: number }): string => {
  pos.i = Math.min(pos.i, chars.length)
  const peek = () => chars[pos.i]
  const next = () => (pos.i < chars.length ? chars[pos.i++] : undefined)
  let out = ""
  for (let c = next(); c !== undefined && c !== "'"; c = next()) {
    if (c !== "\\") {
      out += c
      continue
    }
    const e = next()
    if (e === undefined) break
    const num = (radix: number, max: number, start: number | null): number | null => {
      let n = start
      for (let k = 0; k < max; k++) {
        const d = toDigit(peek(), radix)
        if (d === null) break
        next()
        n = (n ?? 0) * radix + d
      }
      return n
    }
    const simple = Object.hasOwn(SIMPLE_ESCAPES, e) ? SIMPLE_ESCAPES[e] : undefined
    let code: number | null =
      simple !== undefined
        ? simple
        : e === "x"
          ? num(16, 2, null)
          : e === "u"
            ? num(16, 4, null)
            : e === "U"
              ? num(16, 8, null)
              : e >= "0" && e <= "7"
                ? num(8, 2, toDigit(e, 8))
                : null
    if (e === "c") {
      const x = next()
      code = x === undefined ? null : ((x.length === 1 && x >= "a" && x <= "z" ? x.toUpperCase() : x).codePointAt(0) ?? 0) & 0x1f
    }
    out += code === null ? `\\${e}` : code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) ? "\uFFFD" : String.fromCodePoint(code)
  }
  return out.split("\0")[0] ?? ""
}

export const tokenize = (command: string): Array<Token> => {
  const cs = Array.from(command)
  let i = 0
  const peek = () => cs[i]
  const next = () => (i < cs.length ? cs[i++] : undefined)
  const tokens: Array<Token> = []
  let word = ""
  let inWord = false
  let heredocs: Array<readonly [number, boolean]> = []
  const endWord = () => {
    if (!inWord) return
    tokens.push({ t: "Word", w: word })
    word = ""
    inWord = false
  }
  for (let c = next(); c !== undefined; c = next()) {
    if (c === "'") {
      inWord = true
      for (let d = next(); d !== undefined && d !== "'"; d = next()) word += d
    } else if (c === '"') {
      inWord = true
      for (let d = next(); d !== undefined && d !== '"'; d = next()) {
        const n = peek()
        word += d === "\\" && n !== undefined && '"\\$`\n'.includes(n) ? (next() ?? "") : d
      }
    } else if (c === "\\") {
      inWord = true
      const n = next()
      if (n !== undefined && n !== "\n") word += n
    } else if (c === "#" && !inWord) {
      while (peek() !== undefined && peek() !== "\n") next()
    } else if (c === ">") {
      if (inWord && (word === "&" || Array.from(word).every(isAsciiDigit))) {
        word = ""
        inWord = false
      }
      endWord()
      while (peek() === ">" || peek() === "|") next()
      if (peek() === "&") {
        next()
        while (isAsciiDigit(peek()) || peek() === "-") next()
        continue
      }
      tokens.push({ t: "Output" })
    } else if (c === "<") {
      endWord()
      let n = 1
      while (peek() === "<") {
        next()
        n++
      }
      if (n === 2) {
        const stripTabs = peek() === "-"
        if (stripTabs) next()
        heredocs.push([tokens.length, stripTabs])
      }
      tokens.push({ t: "Input" })
    } else if (";&|()\n".includes(c)) {
      if (c === "&" && peek() === ">") {
        endWord()
        word += "&"
        inWord = true
        continue
      }
      endWord()
      if (c === "\n") {
        const started = heredocs
        heredocs = []
        for (const [at, stripTabs] of started) {
          const d = tokens[at + 1]
          if (d?.t !== "Word") continue
          let body = ""
          while (peek() !== undefined) {
            let line = ""
            for (let x = next(); x !== undefined && x !== "\n"; x = next()) line += x
            if (stripTabs) line = line.replace(/^\t+/, "")
            if (line === d.w) break
            body += line + "\n"
          }
          tokens.push({ t: "HereDoc", body })
        }
      }
      if (tokens.at(-1)?.t !== "Control") tokens.push({ t: "Control" })
    } else if (isWs(c)) {
      endWord()
    } else if (c === "$" && peek() === "'") {
      inWord = true
      next()
      const pos = { i }
      word += ansiCQuoted(cs, pos)
      i = pos.i
    } else if (c === "$" && peek() === '"') {
      inWord = true
    } else {
      inWord = true
      word += c
      if (c === "$" && peek() === "$") word += next() ?? ""
    }
  }
  endWord()
  return tokens
}

const WRAPPERS = new Set("sudo env builtin time nice nohup command exec timeout xargs stdbuf".split(" "))
const VALUE_OPTIONS: Readonly<Record<string, readonly [string, ReadonlyArray<string>]>> = {
  sudo: ["ugCDhprtTU", ["--user", "--group", "--close-from", "--chdir", "--host", "--prompt", "--role", "--type", "--command-timeout", "--other-user"]],
  env: ["uCS", ["--unset", "--chdir", "--split-string"]],
  time: ["fo", ["--format", "--output"]],
  nice: ["n", ["--adjustment"]],
  exec: ["a", []],
  timeout: ["sk", ["--signal", "--kill-after"]],
  xargs: ["adEILnPs", ["--arg-file", "--delimiter", "--max-args", "--max-procs", "--max-chars", "--max-lines", "--process-slot-var"]],
  stdbuf: ["ioe", ["--input", "--output", "--error"]],
}

const wrapperOption = (wrapper: string, words: ReadonlyArray<string>, i: number): readonly [number, readonly [string, string] | null] => {
  const word = words[i] ?? ""
  const following = words[i + 1]
  const [short, long] = VALUE_OPTIONS[wrapper] ?? ["", []]
  if (word.startsWith("--")) {
    const eq = word.indexOf("=")
    if (eq >= 0) {
      const name = word.slice(0, eq)
      return long.includes(name) ? [1, [name, word.slice(eq + 1)]] : [1, null]
    }
    return long.includes(word) ? [2, following !== undefined ? [word, following] : null] : [1, null]
  }
  const cluster = word.slice(1)
  let at = 0
  for (const c of cluster) {
    if (short.includes(c)) {
      const rest = cluster.slice(at + c.length)
      return rest === "" ? [2, following !== undefined ? [`-${c}`, following] : null] : [1, [`-${c}`, rest]]
    }
    at += c.length
  }
  return [1, null]
}

interface Simple {
  readonly words: ReadonlyArray<string>
  readonly heredocs: ReadonlyArray<string>
  readonly outputs: ReadonlyArray<string>
}

const eachSimple = (command: string, visit: (simple: Simple) => boolean, wordOnlyOutput = false): boolean => {
  const tokens = tokenize(command)
  let words: Array<string> = []
  let heredocs: Array<string> = []
  let outputs: Array<string> = []
  for (let k = 0; ;) {
    const t = tokens[k++]
    if (t?.t === "Word") words.push(t.w)
    else if (t?.t === "HereDoc") heredocs.push(t.body)
    else if (t?.t === "Output") {
      if (wordOnlyOutput) {
        const next = tokens[k]
        if (next?.t === "Word") {
          k++
          outputs.push(next.w)
        }
      } else {
        const target = tokens[k++]
        if (target?.t === "Word") outputs.push(target.w)
      }
    } else if (t?.t === "Input") {
      if (tokens[k]?.t === "Word") k++
    } else {
      if (visit({ words, heredocs, outputs })) return true
      words = []
      heredocs = []
      outputs = []
      if (k >= tokens.length) return false
    }
  }
}

export const commandChangesCode = (command: string, depth = 0): boolean =>
  eachSimple(command, (s) => s.outputs.some((o) => !scratch(o)) || simpleCommandChangesCode(s, depth))

const RESERVED = new Set(["if", "then", "else", "elif", "while", "until", "do", "!", "{"])

const runs = (command: string, program: string, depth: number): boolean => {
  const found = substitutions(command)
  if (found.unclosed || (depth < 3 && found.bodies.some((body) => runs(body, program, depth + 1)))) return true
  return eachSimple(
    command,
    ({ words, heredocs }) => {
      const split: Array<string> = []
      const i = commandIndex(words, split)
      if (depth < 3 && split.some((script) => runs(script, program, depth + 1))) return true
      const at = words[i]
      const name = at !== undefined ? basename(at) : null
      const args = words.slice(i + 1)
      if (name === program) return true
      if (depth >= 3) return false
      if (name === "bash" || name === "sh" || name === "zsh") return shellScripts(args, heredocs).some((s) => runs(s, program, depth + 1))
      return name === "eval" && runs(args.join(" "), program, depth + 1)
    },
    true,
  )
}

export const runsProgram = (command: string, program: string): boolean => runs(command, program, 0)

export interface Found {
  readonly bodies: Array<string>
  unclosed: boolean
}

export const substitutions = (command: string): Found => {
  const out: Found = { bodies: [], unclosed: false }
  scanSubstitutions(Array.from(command), { i: 0 }, "Script", out)
  return out
}

type Scan = "Script" | "Substitution" | "HereDoc"
const PREFIXES = new Set([...RESERVED, "time", "coproc"])
const separator = (c: string | undefined) => c !== undefined && (isWs(c) || ";&|()<>".includes(c))

const scanSubstitutions = (chars: ReadonlyArray<string>, pos: { i: number }, scan: Scan, out: Found): void => {
  let double = false
  let depth = 0
  let wordStart = true
  let heredocs: Array<readonly [string, boolean, boolean]> = []
  let word = ""
  let atCommand = true
  const cases: Array<boolean> = []
  let pattern = false
  let patternFirst = false
  let afterTime = false
  const next = () => chars[pos.i++]
  const at = (k: number) => chars[k]
  for (let c = next(); c !== undefined; c = next()) {
    let startsWord = false
    if (!double && separator(c)) {
      const w = word
      word = ""
      if (w === "case" && atCommand && !pattern) cases.push(false)
      else if (w === "in" && cases.at(-1) === false) {
        cases[cases.length - 1] = true
        pattern = true
        patternFirst = true
      } else if (w === "esac" && cases.length > 0 && (pattern ? patternFirst : atCommand)) {
        cases.pop()
        pattern = false
      }
      if (w !== "") {
        const timeOption: boolean = afterTime && w.startsWith("-")
        afterTime = atCommand && (w === "time" || timeOption)
        atCommand = atCommand && (PREFIXES.has(w) || timeOption)
        patternFirst = false
      }
      if (c === "\n" || ";&()".includes(c) || (c === "|" && !pattern)) atCommand = true
    }
    if (c === "\\") {
      word += c
      pos.i++
    } else if (c === "$" && at(pos.i) === "$") {
      word += "$$"
      pos.i++
    } else if (c === "$" && at(pos.i) === "(") {
      word += c
      pos.i++
      const start = pos.i
      scanSubstitutions(chars, pos, "Substitution", out)
      const body = chars.slice(start, Math.min(Math.max(pos.i - 1, start), chars.length)).join("")
      const ws = body.split(/[^A-Za-z0-9_]/)
      if (ws.includes("case") && ws.includes("esac")) out.bodies.push(chars.slice(Math.min(start, chars.length)).join(""))
      out.bodies.push(body)
    } else if (c === "`") {
      word += c
      let body = ""
      let closed = false
      for (let d = next(); d !== undefined; d = next()) {
        if (d === "`") {
          closed = true
          break
        }
        body += d === "\\" ? (next() ?? "") : d
      }
      out.unclosed ||= !closed
      out.bodies.push(body)
    } else if (scan === "HereDoc") {
      // Text only in expanded here-documents.
    } else if (c === "$" && !double && at(pos.i) === "'") {
      word += "$'"
      pos.i++
      ansiCQuoted(chars, pos)
    } else if (c === "'" && !double) {
      word += c
      for (let d = next(); d !== undefined && d !== "'"; d = next()) {
        // Single-quoted literal.
      }
    } else if (c === '"') {
      word += c
      double = !double
    } else if (c === "#" && !double && wordStart) {
      while (at(pos.i) !== undefined && at(pos.i) !== "\n") pos.i++
    } else if (c === "(" && !double && scan === "Substitution") {
      if (!pattern) depth++
      startsWord = true
    } else if (c === ")" && !double && scan === "Substitution") {
      if (pattern) pattern = false
      else if (depth === 0) return
      else depth--
      startsWord = true
    } else if (c === "<" && !double && at(pos.i) === "<") {
      pos.i++
      if (at(pos.i) === "<") pos.i++
      else {
        const stripTabs = at(pos.i) === "-"
        if (stripTabs) pos.i++
        while (at(pos.i) === " " || at(pos.i) === "\t") pos.i++
        let delimiter = ""
        let quoted = false
        for (let n = at(pos.i); n !== undefined && !separator(n); n = at(pos.i)) {
          pos.i++
          if (n === "$" && at(pos.i) === "'") {
            quoted = true
            pos.i++
            delimiter += ansiCQuoted(chars, pos)
          } else if (n === "$" && at(pos.i) === '"') {
            // $"..." handled by the next quote.
          } else if (n === "'") {
            quoted = true
            for (let d = next(); d !== undefined && d !== "'"; d = next()) delimiter += d
          } else if (n === '"') {
            quoted = true
            for (let d = next(); d !== undefined && d !== '"'; d = next()) delimiter += d === "\\" ? (next() ?? "") : d
          } else if (n === "\\") {
            quoted = true
            delimiter += next() ?? ""
          } else delimiter += n
        }
        heredocs.push([delimiter, !quoted, stripTabs])
      }
    } else if (c === "\n" && !double) {
      const started = heredocs
      heredocs = []
      for (const [delimiter, expanded, stripTabs] of started) {
        const body: Array<string> = []
        while (pos.i < chars.length) {
          const end = chars.indexOf("\n", pos.i)
          const stop = end < 0 ? chars.length : end
          const line = chars.slice(pos.i, stop).join("")
          pos.i = stop + 1
          if ((stripTabs ? line.replace(/^\t+/, "") : line) === delimiter) break
          body.push(...Array.from(line), "\n")
        }
        if (expanded) scanSubstitutions(body, { i: 0 }, "HereDoc", out)
      }
      startsWord = true
    } else if (!double && (isWs(c) || ";&|".includes(c))) {
      if (c === ";" && (at(pos.i) === ";" || at(pos.i) === "&") && cases.at(-1) === true) {
        pattern = true
        patternFirst = true
      }
      startsWord = true
    } else if (!double) {
      word += c
    }
    wordStart = startsWord
  }
  if (scan === "Substitution") out.unclosed = true
}

const commandIndex = (words: ReadonlyArray<string>, split: Array<string>): number => {
  let i = 0
  for (;;) {
    const before = i
    for (let w = words[i]; w !== undefined; w = words[i]) {
      if (RESERVED.has(w) || w === "coproc") i++
      else if (w === "time") {
        i++
        while (words[i] === "-p" || words[i] === "--") i++
      } else break
    }
    i += programIndex(words.slice(i), split)
    if (i === before) return i
  }
}

const programIndex = (words: ReadonlyArray<string>, split: Array<string>): number => {
  let i = 0
  for (let w = words[i]; w !== undefined; w = words[i]) {
    const eq = w.indexOf("=")
    if (eq > 0 && /^[A-Za-z0-9_]+$/.test(w.slice(0, eq))) i++
    else if (WRAPPERS.has(basename(w))) {
      const wrapper = basename(w)
      i++
      for (let o = words[i]; o !== undefined; o = words[i]) {
        if (o === "--") {
          i++
          break
        }
        if (o.startsWith("-") && o.length > 1) {
          const [taken, value] = wrapperOption(wrapper, words, i)
          if (wrapper === "env" && value !== null && (value[0] === "-S" || value[0] === "--split-string")) split.push(`env ${value[1]}`)
          i = Math.min(i + taken, words.length)
        } else if (isAsciiDigit(o[0]) || o.includes("=")) i++
        else break
      }
    } else break
  }
  return i
}

const GIT_CHANGES = new Set("commit push apply am cherry-pick merge rebase revert mv rm".split(" "))
const WRITE_OPS = new Set("tee touch rm rmdir mkdir truncate".split(" "))
const DEST_OPS = new Set("cp mv install ln rsync".split(" "))

const simpleCommandChangesCode = ({ words, heredocs }: Simple, depth: number): boolean => {
  const i = programIndex(words, [])
  const at = words[i]
  if (at === undefined) return false
  const name = basename(at)
  const args = words.slice(i + 1)
  const operands = () => args.filter((a) => !a.startsWith("-"))
  if (name === "git") return GIT_CHANGES.has(gitSubcommand(args))
  if (name === "gh") return args[0] === "pr" && args[1] === "create"
  if (name === "sed" || name === "perl") {
    return args.some(
      (a) => a.startsWith("--in-place") || (a.startsWith("-") && !a.startsWith("--") && (/^[A-Za-z]*/.exec(a.slice(1))?.[0] ?? "").includes("i")),
    )
  }
  if (name === "patch") return true
  if (WRITE_OPS.has(name)) return operands().some((a) => !scratch(a))
  if (DEST_OPS.has(name)) {
    const last = operands().at(-1)
    return last !== undefined && !scratch(last)
  }
  if (name === "bash" || name === "sh" || name === "zsh") return depth < 3 && shellScripts(args, heredocs).some((s) => commandChangesCode(s, depth + 1))
  return false
}

const shellScripts = (args: ReadonlyArray<string>, heredocs: ReadonlyArray<string>): ReadonlyArray<string> => {
  const p = args.findIndex((a) => a.startsWith("-") && !a.startsWith("--") && a.includes("c"))
  if (p < 0) return heredocs
  const script = args[p + 1]
  return script !== undefined ? [script] : []
}

const basename = (word: string): string => word.slice(word.lastIndexOf("/") + 1)
const scratch = (path: string): boolean => ["/dev/", "/tmp/", "/var/tmp/", "$TMPDIR", "${TMPDIR"].some((p) => path.startsWith(p)) || path === "/tmp"

const gitSubcommand = (args: ReadonlyArray<string>): string => {
  for (let i = 0; i < args.length;) {
    const a = args[i] ?? ""
    if (["-C", "-c", "--git-dir", "--work-tree", "--namespace"].includes(a)) i += 2
    else if (a.startsWith("-")) i++
    else return a
  }
  return ""
}
