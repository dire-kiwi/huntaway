import { createHighlighterCore, type HighlighterCore, type LanguageRegistration, type ThemeRegistration } from "shiki/core"
import { createJavaScriptRegexEngine } from "shiki/engine/javascript"

type Grammar = () => Promise<{ default: LanguageRegistration[] }>
const GRAMMARS: Record<string, Grammar> = {
  typescript: () => import("shiki/langs/typescript.mjs"),
  tsx: () => import("shiki/langs/tsx.mjs"),
  javascript: () => import("shiki/langs/javascript.mjs"),
  jsx: () => import("shiki/langs/jsx.mjs"),
  json: () => import("shiki/langs/json.mjs"),
  jsonc: () => import("shiki/langs/jsonc.mjs"),
  rust: () => import("shiki/langs/rust.mjs"),
  python: () => import("shiki/langs/python.mjs"),
  go: () => import("shiki/langs/go.mjs"),
  java: () => import("shiki/langs/java.mjs"),
  kotlin: () => import("shiki/langs/kotlin.mjs"),
  swift: () => import("shiki/langs/swift.mjs"),
  c: () => import("shiki/langs/c.mjs"),
  cpp: () => import("shiki/langs/cpp.mjs"),
  csharp: () => import("shiki/langs/csharp.mjs"),
  ruby: () => import("shiki/langs/ruby.mjs"),
  php: () => import("shiki/langs/php.mjs"),
  html: () => import("shiki/langs/html.mjs"),
  css: () => import("shiki/langs/css.mjs"),
  scss: () => import("shiki/langs/scss.mjs"),
  less: () => import("shiki/langs/less.mjs"),
  markdown: () => import("shiki/langs/markdown.mjs"),
  yaml: () => import("shiki/langs/yaml.mjs"),
  toml: () => import("shiki/langs/toml.mjs"),
  sql: () => import("shiki/langs/sql.mjs"),
  shellscript: () => import("shiki/langs/shellscript.mjs"),
  fish: () => import("shiki/langs/fish.mjs"),
  powershell: () => import("shiki/langs/powershell.mjs"),
  docker: () => import("shiki/langs/docker.mjs"),
  make: () => import("shiki/langs/make.mjs"),
  just: () => import("shiki/langs/just.mjs"),
  xml: () => import("shiki/langs/xml.mjs"),
  vue: () => import("shiki/langs/vue.mjs"),
  svelte: () => import("shiki/langs/svelte.mjs"),
  astro: () => import("shiki/langs/astro.mjs"),
  lua: () => import("shiki/langs/lua.mjs"),
  ini: () => import("shiki/langs/ini.mjs"),
  graphql: () => import("shiki/langs/graphql.mjs"),
  proto: () => import("shiki/langs/proto.mjs"),
  elixir: () => import("shiki/langs/elixir.mjs"),
  haskell: () => import("shiki/langs/haskell.mjs"),
  scala: () => import("shiki/langs/scala.mjs"),
  dart: () => import("shiki/langs/dart.mjs"),
  zig: () => import("shiki/langs/zig.mjs"),
  nix: () => import("shiki/langs/nix.mjs"),
  terraform: () => import("shiki/langs/terraform.mjs"),
  hcl: () => import("shiki/langs/hcl.mjs"),
  diff: () => import("shiki/langs/diff.mjs"),
  r: () => import("shiki/langs/r.mjs"),
  julia: () => import("shiki/langs/julia.mjs"),
  clojure: () => import("shiki/langs/clojure.mjs"),
  perl: () => import("shiki/langs/perl.mjs"),
  elm: () => import("shiki/langs/elm.mjs"),
  solidity: () => import("shiki/langs/solidity.mjs"),
  cmake: () => import("shiki/langs/cmake.mjs"),
  groovy: () => import("shiki/langs/groovy.mjs"),
  prisma: () => import("shiki/langs/prisma.mjs"),
  nginx: () => import("shiki/langs/nginx.mjs"),
  dotenv: () => import("shiki/langs/dotenv.mjs"),
}

const MAX_LINE_LENGTH = 1000
const FG = "#c9c9d6"
const rule = (scopes: string, foreground?: string, fontStyle?: string) => {
  const settings: { foreground?: string; fontStyle?: string } = {}
  if (foreground) settings.foreground = foreground
  if (fontStyle) settings.fontStyle = fontStyle
  return { scope: scopes.split(","), settings }
}

const THEME: ThemeRegistration = {
  name: "huntaway",
  type: "dark",
  fg: FG,
  bg: "#0b0b0e",
  settings: [
    { settings: { foreground: FG } },
    rule("comment,punctuation.definition.comment,string.comment", "#6e6e82", "italic"),
    rule(
      "keyword,storage,storage.type,storage.modifier,keyword.control,keyword.operator.new,keyword.operator.expression,keyword.operator.word,variable.language,support.type.object.module",
      "#b49cff",
    ),
    rule("keyword.operator,punctuation,meta.brace,punctuation.separator,punctuation.terminator,punctuation.accessor", "#8e8ea6"),
    rule("string,punctuation.definition.string,string.template,markup.inline.raw,markup.raw,markup.fenced_code", "#e0c08c"),
    rule("constant.character.escape,string.regexp,constant.other.character-class.regexp,constant.other.placeholder", "#f5c26b"),
    rule("constant.numeric,constant.language,support.constant,constant.other,variable.other.constant,variable.other.enummember,constant.character", "#f5a97f"),
    rule(
      "entity.name.function,support.function,variable.function,entity.name.method,meta.function-call.generic,entity.name.function.macro,support.function.macro",
      "#82aaff",
    ),
    rule(
      "entity.name.type,entity.name.class,support.type,support.class,entity.other.inherited-class,entity.name.namespace,entity.name.module,storage.type.primitive,entity.name.type.primitive,entity.name.scope-resolution",
      "#6fd3d3",
    ),
    rule(
      "variable.other.property,variable.other.object.property,support.variable.property,meta.object-literal.key,support.type.property-name,entity.name.tag.yaml,variable.other.member,entity.other.attribute-name.class.css",
      "#b3bce6",
    ),
    rule("entity.name.tag,punctuation.definition.tag,support.class.component", "#f38ba8"),
    rule("entity.other.attribute-name", "#c4a7e7"),
    rule(
      "meta.decorator,punctuation.decorator,entity.name.function.decorator,meta.attribute,entity.name.lifetime,storage.modifier.lifetime,punctuation.definition.annotation",
      "#f5c26b",
    ),
    rule("markup.heading,entity.name.section,markup.heading punctuation.definition.heading", "#8f8ff9", "bold"),
    rule("markup.bold", undefined, "bold"),
    rule("markup.italic", undefined, "italic"),
    rule("markup.underline.link,string.other.link,markup.link", "#7c7cf8"),
    rule("markup.list punctuation.definition.list,markup.quote", "#9a9aab"),
    rule("markup.inserted", "#6ee7b7"),
    rule("markup.deleted", "#fca5a5"),
    rule("meta.diff.header,meta.diff.range", "#7c7cf8"),
    rule("invalid,invalid.illegal", "#f87171"),
  ],
}

let highlighter: Promise<HighlighterCore> | null = null
const loaded = new Map<string, Promise<void>>()
const styles: string[] = []
const styleIds = new Map<string, number>()

const styleId = (color: string | undefined, fontStyle: number | undefined) => {
  const k = `${(color ?? FG).toLowerCase()}|${fontStyle && fontStyle > 0 ? fontStyle : 0}`
  let i = styleIds.get(k)
  if (i === undefined) {
    styleIds.set(k, (i = styles.length))
    styles.push(k)
  }
  return i
}
styleId(FG, 0)

const answer = (message: unknown) => self.postMessage(message, { transfer: [] })

self.addEventListener("message", (e: MessageEvent<{ id: number; lang: string; texts: string[] }>) => {
  const { id, lang, texts } = e.data
  const grammar = GRAMMARS[lang]
  if (!grammar) {
    answer({ id })
    return
  }
  void (highlighter ??= createHighlighterCore({ themes: [THEME], langs: [], engine: createJavaScriptRegexEngine({ forgiving: true }) }))
    .then((h) => {
      const loading = loaded.get(lang) ?? grammar().then((m) => h.loadLanguage(m.default))
      loaded.set(lang, loading)
      return loading.then(() => h)
    })
    .then((h) =>
      answer({
        id,
        lines: texts.map((text) =>
          h.codeToTokensBase(text, { lang, theme: "huntaway", tokenizeMaxLineLength: MAX_LINE_LENGTH, tokenizeTimeLimit: 200 }).map((line) => {
            const runs: [number, number][] = []
            for (const t of line) {
              const style = styleId(t.color, t.fontStyle)
              const last = runs.at(-1)
              if (last && last[1] === style) last[0] += t.content.length
              else runs.push([t.content.length, style])
            }
            return runs
          }),
        ),
        styles,
      }),
    )
    .catch(() => answer({ id }))
})
