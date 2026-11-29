// Writes rust/markdown/fixtures/hast.json: each fixtures/*.md as react-markdown turns it into elements (remark-parse,
// remark-gfm, remark-rehype, as apps/web's MarkdownView has them), simplified to what the page shows: tags, a few
// attributes, and text (white space between blocks dropped). An image is the link MarkdownView draws for it. parse.rs's
// `blocks_are_react_markdowns` checks that the Rust parser's document is the same tree.
//
//   node rust/markdown/tools/hast.mjs
import fs from "node:fs"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const here = path.join(root, "rust/markdown")
const web = createRequire(path.join(root, "apps/web/package.json"))
const md = createRequire(web.resolve("react-markdown"))
const load = (req, spec) => import(pathToFileURL(req.resolve(spec)).href)
const { unified } = await load(md, "unified")
const remarkParse = (await load(md, "remark-parse")).default
const remarkRehype = (await load(md, "remark-rehype")).default
const remarkGfm = (await load(web, "remark-gfm")).default
const { defaultUrlTransform } = await load(web, "react-markdown")

const KEEP = ["href", "start", "type", "checked"]
function simplify(node) {
  if (node.type === "text") return node.value
  if (node.type === "raw") return node.value
  if (node.type !== "element" && node.type !== "root") return null
  let children = (node.children ?? []).map(simplify).filter((c) => c !== null)
  // Text beside text, as one.
  children = children.reduce((out, c) => {
    if (typeof c === "string" && typeof out.at(-1) === "string") out[out.length - 1] += c
    else out.push(c)
    return out
  }, [])
  // The line break after a `<br>` is white space the page doesn't show.
  children = children.map((c, i) => (typeof c === "string" && Array.isArray(children[i - 1]) && children[i - 1][0] === "br" ? c.replace(/^\n/, "") : c))
  if (node.type === "root") return children.map((c) => (typeof c === "string" ? c.trim() : c)).filter((c) => c !== "")
  const p = node.properties ?? {}
  if (node.tagName === "img") {
    const src = defaultUrlTransform(String(p.src ?? ""))
    return ["a", { href: src }, [p.alt || src]]
  }
  const attrs = {}
  for (const k of KEEP) if (p[k] !== undefined && p[k] !== false) attrs[k] = p[k] === true ? true : String(p[k])
  // react-markdown's URL check, as it renders.
  if (attrs.href !== undefined) attrs.href = defaultUrlTransform(attrs.href)
  const cls = (p.className ?? []).filter((c) => ["contains-task-list", "task-list-item"].includes(c) || c.startsWith("language-"))
  if (cls.length) attrs.class = cls.join(" ")
  // Footnotes' links go to ids made from their labels: what they show is what's compared.
  if (p.dataFootnoteRef !== undefined || p.dataFootnoteBackref !== undefined) delete attrs.href
  // White space between blocks inside a block element (a loose list item's "\n") isn't shown.
  const block = ["ul", "ol", "li", "blockquote", "table", "thead", "tbody", "tr", "section"].includes(node.tagName)
  if (block) children = children.filter((c) => typeof c !== "string" || c.trim() !== "")
  // Nor is the line break between a tight item's text and a list in it.
  const blocks = ["ul", "ol", "p", "pre", "blockquote", "table", "hr"]
  children = children.map((c, i) => (typeof c === "string" && blocks.includes(children[i + 1]?.[0]) ? c.trimEnd() : c))
  return [node.tagName, attrs, children]
}

const out = {}
for (const file of fs
  .readdirSync(path.join(here, "fixtures"))
  .filter((f) => f.endsWith(".md"))
  .sort()) {
  const text = fs.readFileSync(path.join(here, "fixtures", file), "utf8")
  const processor = unified().use(remarkParse).use(remarkGfm).use(remarkRehype, { allowDangerousHtml: true })
  const hast = await processor.run(processor.parse(text))
  out[file] = simplify(hast)
}
fs.writeFileSync(path.join(here, "fixtures/hast.json"), `${JSON.stringify(out, null, 1)}\n`)
console.log(`wrote ${Object.keys(out).length} documents to rust/markdown/fixtures/hast.json`)
