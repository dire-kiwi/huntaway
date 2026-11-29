import { Result, Schema } from "effect"
import { GuideCommentId, SubjectId } from "./ids.ts"
import { Timestamp } from "./time.ts"

// A subject's guide (HE-137, docs/plan/16-learning.md, "The guide"): pages of Markdown the subject's agent writes in its
// thread's folder (`guide/*.md`) and publishes to the board (`guide_publish`), read on the subject's page. A page's
// `editor` fences are code editors on real files (the project's repository, or the thread's folder), and its text can
// be asked about: a question is a comment on a passage, which the subject's agent answers (`guide_answer`).

// ---- files -----------------------------------------------------------------------------------------------------

/**
 * Where a guide's file is: the project's repository (`repo`, read as it is now, never written), or the subject's
 * thread's own folder (`work`: an exercise's starter, a script the agent wrote).
 */
export const GuideRoot = Schema.Literals(["repo", "work"])
export type GuideRoot = typeof GuideRoot.Type

/** A file of a guide: its root and its path under it (`packages/a2ui/src/check.ts`), with `/` between its parts. */
export const GuideFileRef = Schema.Struct({ root: GuideRoot, path: Schema.String })
export interface GuideFileRef extends Schema.Schema.Type<typeof GuideFileRef> {}

/** `repo:packages/a2ui/src/check.ts`: a file as a guide names it. */
export const fileRefText = (ref: GuideFileRef): string => `${ref.root}:${ref.path}`

const isRoot = Schema.is(GuideRoot)

/** `repo:<path>` or `work:<path>` as a file; null for anything else. */
export const fileRefOf = (text: string): GuideFileRef | null => {
  const at = text.indexOf(":")
  const root = text.slice(0, at)
  const path = text.slice(at + 1)
  return at > 0 && isRoot(root) && path !== "" ? { root, path } : null
}

/**
 * A file as an editor is given it. `content` is the user's own copy when they have edited it (`edited`: kept in the
 * thread's folder under `edits/`, never in the repository), else the file as it is. `uri` is the file's own `file://`
 * address on its host, which a language server knows it by.
 */
export const GuideFile = Schema.Struct({
  root: GuideRoot,
  path: Schema.String,
  content: Schema.String,
  edited: Schema.Boolean,
  /** Its language as a language server names it (`typescript`, `rust`…), from its name; null when unknown. */
  language: Schema.NullOr(Schema.String),
  uri: Schema.String,
})
export interface GuideFile extends Schema.Schema.Type<typeof GuideFile> {}

/** The most a guide's file may hold, in characters: an editor is for reading a file, not a build's output. */
export const GUIDE_FILE_MAX = 1_000_000

// By extension: the language ids of the Language Server Protocol (which Monaco shares, but for the React dialects).
const LANGUAGES: Readonly<Record<string, string>> = {
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  tsx: "typescriptreact",
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  jsx: "javascriptreact",
  rs: "rust",
  go: "go",
  py: "python",
  c: "c",
  h: "c",
  cc: "cpp",
  cpp: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  java: "java",
  kt: "kotlin",
  rb: "ruby",
  php: "php",
  cs: "csharp",
  swift: "swift",
  lua: "lua",
  zig: "zig",
  json: "json",
  jsonc: "json",
  md: "markdown",
  mdx: "markdown",
  yaml: "yaml",
  yml: "yaml",
  toml: "toml",
  html: "html",
  css: "css",
  scss: "scss",
  sql: "sql",
  sh: "shellscript",
  bash: "shellscript",
  zsh: "shellscript",
  xml: "xml",
  dockerfile: "dockerfile",
}

/** A file's language from its name, as a language server names it; null when it isn't known. */
export const languageOf = (path: string): string | null => {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase()
  if (name === "dockerfile") return "dockerfile"
  const dot = name.lastIndexOf(".")
  return dot < 0 ? null : (LANGUAGES[name.slice(dot + 1)] ?? null)
}

// ---- the fences ------------------------------------------------------------------------------------------------

/** The fence that is a code editor on a file: ` ```editor repo:src/x.ts lines=12-30 `. */
export const EDITOR_FENCE = "editor"

/** The fence that is an answer kept folded until the reader opens it (Markdown inside). */
export const ANSWER_FENCE = "answer"

/** The fewest and the most lines an editor shows at once. */
export const EDITOR_LINES = { min: 3, max: 40, default: 18 } as const

/** An `editor` fence, read: the file, the lines it opens on, how tall it is, and its caption. */
export interface EditorBlock {
  readonly file: GuideFileRef
  /** The lines the guide is about (from 1, both shown): the editor opens on them, marked. */
  readonly lines: { readonly start: number; readonly end: number } | null
  /** How many lines tall, when the guide says. */
  readonly height: number | null
  readonly title: string | null
  /** The guide only shows it: the reader can't type in it. */
  readonly readonly: boolean
}

/** A fence's words: split on spaces, a quoted part (`title="How it runs"`) kept whole. */
const words = (meta: string): ReadonlyArray<string> => (meta.match(/(?:[^\s"]+|"[^"]*")+/g) ?? []).map((w) => w.replaceAll('"', ""))

const wholeNumber = (text: string): number | null => (/^\d{1,7}$/.test(text) ? Number.parseInt(text, 10) : null)

/** What follows `editor` on a fence's first line, as the editor it asks for, or why it can't be read. */
export const parseEditorFence = (meta: string): Result.Result<EditorBlock, string> => {
  const [first, ...rest] = words(meta.trim())
  const file = first === undefined ? null : fileRefOf(first)
  if (file === null) {
    return Result.fail(`an editor names its file first, as repo:<path> (the project's repository) or work:<path> (your folder): "${meta.trim()}"`)
  }
  if (file.path.startsWith("/") || file.path.split("/").some((part) => part === ".." || part === "")) {
    return Result.fail(`"${file.path}" isn't a path inside ${file.root === "repo" ? "the repository" : "your folder"}: no leading /, no ..`)
  }
  let lines: EditorBlock["lines"] = null
  let height: number | null = null
  let title: string | null = null
  let readonly = false
  for (const word of rest) {
    const eq = word.indexOf("=")
    const key = eq < 0 ? word : word.slice(0, eq)
    const value = eq < 0 ? "" : word.slice(eq + 1)
    if (key === "readonly" && eq < 0) readonly = true
    else if (key === "title" && value !== "") title = value
    else if (key === "height") {
      const n = wholeNumber(value)
      if (n === null || n < EDITOR_LINES.min || n > EDITOR_LINES.max) {
        return Result.fail(`height is a number of lines from ${EDITOR_LINES.min} to ${EDITOR_LINES.max}: "${word}"`)
      }
      height = n
    } else if (key === "lines") {
      const [from, to, more] = value.split("-")
      const start = wholeNumber(from ?? "")
      const end = to === undefined ? start : wholeNumber(to)
      if (start === null || end === null || more !== undefined || start < 1 || end < start) {
        return Result.fail(`lines is one line (lines=12) or a range (lines=12-30), from 1: "${word}"`)
      }
      lines = { start, end }
    } else return Result.fail(`an editor takes lines=, height=, title="…" and readonly, not "${word}"`)
  }
  return Result.succeed({ file, lines, height, title, readonly })
}

// ---- pages -----------------------------------------------------------------------------------------------------

/** A page of a guide, as published. */
export const GuidePage = Schema.Struct({
  /** Its name in the guide and in its address: `index`, `how-a-chart-runs`. */
  path: Schema.String,
  /** Its first heading, or its path when it has none. */
  title: Schema.String,
  /** Markdown, with `editor` and `answer` fences. */
  content: Schema.String,
  /** When what it says last changed. */
  updated_at: Timestamp,
})
export interface GuidePage extends Schema.Schema.Type<typeof GuidePage> {}

// ---- questions on the guide --------------------------------------------------------------------------------------

/** Something said under a passage: the user's question (or reply), or the agent's answer. Markdown. */
export const GuideMessage = Schema.Struct({ by: Schema.Literals(["user", "agent"]), text: Schema.String, at: Timestamp })
export interface GuideMessage extends Schema.Schema.Type<typeof GuideMessage> {}

/**
 * Where on its page a question is: the words just before the passage quoted (to tell one occurrence from another), or
 * the file of an editor and the lines selected in it. A question with neither is on the page as a whole.
 */
export const GuideAnchor = Schema.Struct({
  before: Schema.optionalKey(Schema.String),
  file: Schema.optionalKey(GuideFileRef),
  start: Schema.optionalKey(Schema.Int),
  end: Schema.optionalKey(Schema.Int),
})
export interface GuideAnchor extends Schema.Schema.Type<typeof GuideAnchor> {}

/** A question asked on a guide's page, with what was said under it since (oldest first). */
export const GuideComment = Schema.Struct({
  id: GuideCommentId,
  subject_id: SubjectId,
  /** `C<number>`, as the user and the agent say it. */
  number: Schema.Int,
  /** The page's path. */
  page: Schema.String,
  /** The passage it's about, as selected ("" for the page as a whole). */
  quote: Schema.String,
  anchor: GuideAnchor,
  messages: Schema.Array(GuideMessage),
  /** The user has what they asked for: it's folded away. */
  resolved: Schema.Boolean,
  created_at: Timestamp,
  updated_at: Timestamp,
})
export interface GuideComment extends Schema.Schema.Type<typeof GuideComment> {}

/** Whether a question still waits for the agent: the last thing said under it is the user's. */
export const awaitsAnswer = (c: Pick<GuideComment, "messages" | "resolved">): boolean => !c.resolved && c.messages.at(-1)?.by === "user"

/** The longest a passage quoted, the words before it, and a question may be. */
export const GUIDE_QUOTE_MAX = 2_000
export const GUIDE_BEFORE_MAX = 80
export const GUIDE_QUESTION_MAX = 8_000

/** A subject's guide as `learning.guide` gives it: its pages in reading order, and the questions asked on it. */
export const LearningGuide = Schema.Struct({
  subject_id: SubjectId,
  /** When it was last published; null while it has none. */
  published_at: Schema.NullOr(Timestamp),
  pages: Schema.Array(GuidePage),
  comments: Schema.Array(GuideComment),
})
export interface LearningGuide extends Schema.Schema.Type<typeof LearningGuide> {}

/** What `learning.ask` takes: a question on a passage of a page. */
export const NewGuideQuestion = Schema.Struct({
  page: Schema.String,
  quote: Schema.optional(Schema.String),
  anchor: Schema.optional(GuideAnchor),
  text: Schema.String,
})
export interface NewGuideQuestion extends Schema.Schema.Type<typeof NewGuideQuestion> {}

// ---- language servers ------------------------------------------------------------------------------------------

/**
 * The language servers the board knows how to run on a host, each with the languages it serves (as the protocol names
 * them). What a host runs for each is its own to find (`apps/server/src/lsp/servers.ts`); a client keeps one connection
 * to a server for all its languages.
 */
export const LANGUAGE_SERVERS = [
  { id: "typescript", name: "TypeScript", languages: ["typescript", "typescriptreact", "javascript", "javascriptreact"] },
  { id: "rust", name: "rust-analyzer", languages: ["rust"] },
  { id: "go", name: "gopls", languages: ["go"] },
  { id: "python", name: "Pyright", languages: ["python"] },
  { id: "clangd", name: "clangd", languages: ["c", "cpp"] },
] as const satisfies ReadonlyArray<{ readonly id: string; readonly name: string; readonly languages: ReadonlyArray<string> }>

/** A language server's id. */
export type LanguageServerId = (typeof LANGUAGE_SERVERS)[number]["id"]

/** The server for a language; null when the board knows none. */
export const languageServerFor = (language: string): (typeof LANGUAGE_SERVERS)[number] | null =>
  LANGUAGE_SERVERS.find((s) => s.languages.some((l) => l === language)) ?? null

/**
 * What opens a language server's socket once, within a minute (`/api/lsp/<ticket>`: a text frame is one JSON-RPC
 * message of the Language Server Protocol, either way), and what its client needs to know of it: the folders it works
 * in, as `file://` addresses on the host. The host itself tells the server those folders and its options (it writes
 * them into the client's `initialize`), so a client need not know them.
 */
export const LanguageServerTicket = Schema.Struct({
  ticket: Schema.String,
  /** The server: `typescript`, and its name as shown ("TypeScript"). */
  id: Schema.String,
  name: Schema.String,
  /** The languages it serves, as the protocol names them: what its client opens in it. */
  languages: Schema.Array(Schema.String),
  /** The project's repository, and the subject's thread's folder. */
  repo_uri: Schema.String,
  work_uri: Schema.String,
})
export interface LanguageServerTicket extends Schema.Schema.Type<typeof LanguageServerTicket> {}

/** What a client sends a language server's socket to say it's still there (not a message of the protocol). */
export const LSP_PING = "ping"
