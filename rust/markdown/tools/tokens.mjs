// Writes rust/markdown/fixtures/tokens.json: the code blocks of fixtures/*.md and samples/*, highlighted by shiki as
// the web's worker highlights them (apps/web/src/components/changes/highlight.worker.ts: the JavaScript regex engine,
// forgiving, and its theme, grammars/theme.json), as each line's runs of [text, colour, font style]. highlight.rs's
// `tokens_split_as_shikis` checks that the Rust highlighter gives the same.
//
//   node rust/markdown/tools/tokens.mjs
import fs from "node:fs"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const here = path.join(root, "rust/markdown")
const require = createRequire(path.join(root, "apps/web/package.json"))
const load = (spec) => import(pathToFileURL(require.resolve(spec)).href)
const { createHighlighterCore } = await load("shiki/core")
const { createJavaScriptRegexEngine } = await load("shiki/engine/javascript")
const list = JSON.parse(fs.readFileSync(path.join(here, "grammars/list.json"), "utf8"))
const names = JSON.parse(fs.readFileSync(path.join(here, "grammars/names.json"), "utf8"))
const vscode = JSON.parse(fs.readFileSync(path.join(here, "grammars/theme.json"), "utf8"))
const theme = {
  name: vscode.name,
  type: vscode.type,
  fg: vscode.colors["editor.foreground"],
  bg: vscode.colors["editor.background"],
  settings: vscode.tokenColors,
}

// The fences of the fixtures, in the language highlight.ts's fenceLang gives them.
const grammars = new Set([...Object.values(names.byExt), ...Object.values(names.byName)])
const fenceLang = (info) => {
  const name = info.trim().toLowerCase()
  if (!name) return null
  return grammars.has(name) ? name : (names.byExt[name] ?? names.byName[name] ?? null)
}
const cases = []
for (const file of fs
  .readdirSync(path.join(here, "fixtures"))
  .filter((f) => f.endsWith(".md"))
  .sort()) {
  const md = fs.readFileSync(path.join(here, "fixtures", file), "utf8")
  for (const m of md.matchAll(/^```(\S*)[^\n]*\n([\s\S]*?)\n```$/gm)) {
    const lang = fenceLang(m[1])
    if (lang) cases.push({ lang, text: m[2] })
  }
}
const samples = path.join(here, "fixtures/samples")
for (const file of fs.existsSync(samples) ? fs.readdirSync(samples).sort() : []) {
  const lang = names.byExt[path.extname(file).slice(1)]
  if (lang) cases.push({ lang, text: fs.readFileSync(path.join(samples, file), "utf8").replace(/\n$/, "") })
}

const h = await createHighlighterCore({ themes: [theme], langs: [], engine: createJavaScriptRegexEngine({ forgiving: true }) })
const langsDir = path.join(path.dirname(require.resolve("shiki/package.json")), "dist/langs")
for (const lang of new Set(cases.map((c) => c.lang))) {
  const file = Object.entries(list).find(([l]) => l === lang)?.[0]
  if (!file) throw new Error(`no grammar for ${lang}`)
  await h.loadLanguage((await import(pathToFileURL(path.join(langsDir, `${lang}.mjs`)).href)).default)
}
const out = cases.map(({ lang, text }) => ({
  lang,
  text,
  lines: h.codeToTokensBase(text, { lang, theme: theme.name, tokenizeMaxLineLength: 1000, tokenizeTimeLimit: 200 }).map((line) => {
    const runs = []
    for (const t of line) {
      const style = [(t.color ?? theme.fg).toLowerCase(), t.fontStyle && t.fontStyle > 0 ? t.fontStyle : 0]
      const last = runs.at(-1)
      if (last && last[1] === style[0] && last[2] === style[1]) last[0] += t.content
      else runs.push([t.content, ...style])
    }
    return runs
  }),
}))
fs.writeFileSync(path.join(here, "fixtures/tokens.json"), `${JSON.stringify(out, null, 1)}\n`)
console.log(`wrote ${out.length} code blocks to rust/markdown/fixtures/tokens.json`)
