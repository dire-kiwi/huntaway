// Writes rust/markdown/grammars/: the TextMate grammars the web's highlighter loads (apps/web/src/components/changes/
// highlight.worker.ts, GRAMMARS), taken from the same shiki package, one file per grammar with the grammars they embed
// (`<name>.json.deflate`: its JSON, raw-deflated, a tenth of the size in the repository and the wasm); list.json, each
// language the worker knows and the grammars it needs; names.json, the languages by file extension and name; and
// theme.json, the worker's theme. The small files are then formatted as `pnpm check` wants them.
//
//   node rust/markdown/tools/grammars.mjs
//
// Run it again when apps/web's shiki changes. The worker's languages are read from its source, so the two can't drift.
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"
import { deflateRawSync } from "node:zlib"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const out = path.join(root, "rust/markdown/grammars")
const worker = fs.readFileSync(path.join(root, "apps/web/src/components/changes/highlight.worker.ts"), "utf8")
const langs = [...worker.matchAll(/^\s+"?([\w-]+)"?: \(\) => import\("shiki\/langs\/([\w-]+)\.mjs"\)/gm)].map((m) => [m[1], m[2]])
if (langs.length < 10) throw new Error(`found only ${langs.length} languages in highlight.worker.ts`)

const require = createRequire(path.join(root, "apps/web/package.json"))
const shikiLangs = path.dirname(require.resolve("shiki/package.json"))

fs.rmSync(out, { recursive: true, force: true })
fs.mkdirSync(out, { recursive: true })
const written = new Set()
const list = {}
for (const [lang, file] of langs) {
  const mod = await import(pathToFileURL(path.join(shikiLangs, "dist/langs", `${file}.mjs`)).href)
  const regs = mod.default
  list[lang] = regs.map((g) => g.name)
  for (const g of regs) {
    if (written.has(g.name)) continue
    written.add(g.name)
    fs.writeFileSync(path.join(out, `${g.name}.json.deflate`), deflateRawSync(JSON.stringify(g), { level: 9 }))
  }
}
fs.writeFileSync(path.join(out, "list.json"), `${JSON.stringify(list, null, 1)}\n`)

// The languages by file extension and by file name (highlight.ts's BY_EXT and BY_NAME), which a fence's info is also
// looked up in (`fenceLang`).
const highlight = fs.readFileSync(path.join(root, "apps/web/src/components/changes/highlight.ts"), "utf8")
const table = (name) => {
  const body = new RegExp(`const ${name}: Record<string, string> = \\{([^}]*)\\}`).exec(highlight)?.[1]
  if (!body) throw new Error(`no ${name} in highlight.ts`)
  return Object.fromEntries([...body.matchAll(/^\s+"?([^":\s]+)"?: "([\w-]+)",?$/gm)].map((m) => [m[1], m[2]]))
}
fs.writeFileSync(path.join(out, "names.json"), `${JSON.stringify({ byExt: table("BY_EXT"), byName: table("BY_NAME") }, null, 1)}\n`)

// The worker's theme (its THEME, an object literal of plain values), as a VS Code theme: `fg` and `bg` become the
// editor's colours, `settings` its token colours.
const fg = /^const FG = ("#[0-9a-f]+")$/m.exec(worker)?.[1]
const literal = /^const THEME: ThemeRegistration = (\{[\s\S]*?\n\})$/m.exec(worker)?.[1]
if (!fg || !literal) throw new Error("no FG or THEME in highlight.worker.ts")
const theme = new Function("FG", `return (${literal})`)(JSON.parse(fg))
const vscode = {
  name: theme.name,
  type: theme.type,
  colors: { "editor.foreground": theme.fg, "editor.background": theme.bg },
  tokenColors: theme.settings,
}
fs.writeFileSync(path.join(out, "theme.json"), `${JSON.stringify(vscode, null, 1)}\n`)
execFileSync("pnpm", ["exec", "vp", "fmt", "rust/markdown/grammars/list.json", "rust/markdown/grammars/names.json", "rust/markdown/grammars/theme.json"], {
  cwd: root,
  stdio: "inherit",
})
const version = JSON.parse(fs.readFileSync(path.join(shikiLangs, "package.json"), "utf8")).version
console.log(`wrote ${written.size} grammars for ${langs.length} languages (shiki ${version}) to ${path.relative(root, out)}`)
