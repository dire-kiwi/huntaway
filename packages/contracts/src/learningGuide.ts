import { Result, Schema } from "effect"
import { GuideCommentId, SubjectId } from "./ids.ts"
import { NullStr, OptKeyStr, OptStr, StrArr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const GuideRoot = Schema.Literals(["repo", "work"])
export type GuideRoot = typeof GuideRoot.Type

export const GuideFileRef = Schema.Struct({ root: GuideRoot, path: Schema.String })
export interface GuideFileRef extends Schema.Schema.Type<typeof GuideFileRef> {}

export const fileRefText = (ref: GuideFileRef): string => `${ref.root}:${ref.path}`

const isRoot = Schema.is(GuideRoot)
const fileRefOf = (text: string): GuideFileRef | null => {
  const at = text.indexOf(":")
  const root = text.slice(0, at)
  const path = text.slice(at + 1)
  return at > 0 && isRoot(root) && path !== "" ? { root, path } : null
}

export const GuideFile = Schema.Struct({
  root: GuideRoot,
  path: Schema.String,
  content: Schema.String,
  edited: Schema.Boolean,
  language: NullStr,
  uri: Schema.String,
})
export interface GuideFile extends Schema.Schema.Type<typeof GuideFile> {}

export const GUIDE_FILE_MAX = 1_000_000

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

export const languageOf = (path: string): string | null => {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase()
  if (name === "dockerfile") return "dockerfile"
  const dot = name.lastIndexOf(".")
  return dot < 0 ? null : (LANGUAGES[name.slice(dot + 1)] ?? null)
}

export const EDITOR_FENCE = "editor"
export const ANSWER_FENCE = "answer"
export const EDITOR_LINES = { min: 3, max: 40, default: 18 } as const

export interface EditorBlock {
  readonly file: GuideFileRef
  readonly lines: { readonly start: number; readonly end: number } | null
  readonly height: number | null
  readonly title: string | null
  readonly readonly: boolean
}

const words = (meta: string): ReadonlyArray<string> => (meta.match(/(?:[^\s"]+|"[^"]*")+/g) ?? []).map((w) => w.replaceAll('"', ""))
const wholeNumber = (text: string): number | null => (/^\d{1,7}$/.test(text) ? Number.parseInt(text, 10) : null)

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

export const GuidePage = Schema.Struct({ path: Schema.String, title: Schema.String, content: Schema.String, updated_at: Timestamp })
export interface GuidePage extends Schema.Schema.Type<typeof GuidePage> {}

export const GuideMessage = Schema.Struct({ by: Schema.Literals(["user", "agent"]), text: Schema.String, at: Timestamp })
export interface GuideMessage extends Schema.Schema.Type<typeof GuideMessage> {}

export const GuideAnchor = Schema.Struct({
  before: OptKeyStr,
  file: Schema.optionalKey(GuideFileRef),
  start: Schema.optionalKey(Schema.Int),
  end: Schema.optionalKey(Schema.Int),
})
export interface GuideAnchor extends Schema.Schema.Type<typeof GuideAnchor> {}

export const GuideComment = Schema.Struct({
  id: GuideCommentId,
  subject_id: SubjectId,
  number: Schema.Int,
  page: Schema.String,
  quote: Schema.String,
  anchor: GuideAnchor,
  messages: Schema.Array(GuideMessage),
  resolved: Schema.Boolean,
  created_at: Timestamp,
  updated_at: Timestamp,
})
export interface GuideComment extends Schema.Schema.Type<typeof GuideComment> {}

export const awaitsAnswer = (c: Pick<GuideComment, "messages" | "resolved">): boolean => !c.resolved && c.messages.at(-1)?.by === "user"

export const GUIDE_QUOTE_MAX = 2_000
export const GUIDE_BEFORE_MAX = 80
export const GUIDE_QUESTION_MAX = 8_000

export const LearningGuide = Schema.Struct({
  subject_id: SubjectId,
  published_at: Schema.NullOr(Timestamp),
  pages: Schema.Array(GuidePage),
  comments: Schema.Array(GuideComment),
})
export interface LearningGuide extends Schema.Schema.Type<typeof LearningGuide> {}

export const NewGuideQuestion = Schema.Struct({ page: Schema.String, quote: OptStr, anchor: Schema.optional(GuideAnchor), text: Schema.String })
export interface NewGuideQuestion extends Schema.Schema.Type<typeof NewGuideQuestion> {}

export const LANGUAGE_SERVERS = [
  { id: "typescript", name: "TypeScript", languages: ["typescript", "typescriptreact", "javascript", "javascriptreact"] },
  { id: "rust", name: "rust-analyzer", languages: ["rust"] },
  { id: "go", name: "gopls", languages: ["go"] },
  { id: "python", name: "Pyright", languages: ["python"] },
  { id: "clangd", name: "clangd", languages: ["c", "cpp"] },
] as const satisfies ReadonlyArray<{ readonly id: string; readonly name: string; readonly languages: ReadonlyArray<string> }>

export type LanguageServerId = (typeof LANGUAGE_SERVERS)[number]["id"]

export const languageServerFor = (language: string): (typeof LANGUAGE_SERVERS)[number] | null =>
  LANGUAGE_SERVERS.find((s) => s.languages.some((l) => l === language)) ?? null

export const LanguageServerTicket = Schema.Struct({
  ticket: Schema.String,
  id: Schema.String,
  name: Schema.String,
  languages: StrArr,
  repo_uri: Schema.String,
  work_uri: Schema.String,
})
export interface LanguageServerTicket extends Schema.Schema.Type<typeof LanguageServerTicket> {}

export const LSP_PING = "ping"
