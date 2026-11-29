// Writes <kebab-name>.svg for every lucide icon the web UI uses (the names apps/web/src imports from lucide-react, the
// a2ui catalog's `Icons.<Name>` included), as lucide-react draws it (24x24, stroke currentColor, width 2, round caps),
// and ../../src/icons.rs, the `Icon` enum of them with their asset paths. Run from this folder after `pnpm install`:
// `node gen-lucide.mjs`. GPUI draws an SVG as a mask in the element's text colour, as `currentColor` is drawn.
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, "../../../..")
const web = path.join(root, "apps/web")
const lucide = path.join(web, "node_modules/lucide-react/dist/esm")

// The names the web UI uses.
const names = new Set()
const walk = (dir) => {
  for (const f of fs.readdirSync(dir)) {
    const p = path.join(dir, f)
    if (fs.statSync(p).isDirectory()) walk(p)
    else if (/\.tsx?$/.test(f)) {
      const src = fs.readFileSync(p, "utf8")
      for (const m of src.matchAll(/import\s*(?:type\s*)?\{([^}]*)\}\s*from\s*"lucide-react"/g))
        for (const part of m[1].split(",")) {
          const name = part
            .trim()
            .replace(/^type\s+/, "")
            .split(/\s+as\s+/)[0]
            .trim()
          if (name) names.add(name)
        }
      for (const m of src.matchAll(/\bIcons\.([A-Z][A-Za-z0-9]+)/g)) names.add(m[1])
    }
  }
}
walk(path.join(web, "src"))
for (const t of ["LucideIcon", "LucideProps", "IconNode"]) names.delete(t)

// Each name (an alias, often) to its icon's module, from the package's index.
const index = fs.readFileSync(path.join(lucide, "lucide-react.mjs"), "utf8")
const fileOf = new Map()
for (const m of index.matchAll(/export \{([^}]*)\} from '\.\/icons\/([\w-]+)\.mjs'/g))
  for (const part of m[1].split(",")) {
    const alias = part.trim().match(/as (\w+)$/)?.[1]
    if (alias) fileOf.set(alias, m[2])
  }

const attrs = (o) =>
  Object.entries(o)
    .filter(([k]) => k !== "key")
    .map(([k, v]) => ` ${k}="${v}"`)
    .join("")
const variants = []
const written = new Set()
for (const name of [...names].sort()) {
  const file = fileOf.get(name)
  if (!file) throw new Error(`lucide-react has no icon ${name}`)
  variants.push([name, file])
  if (written.has(file)) continue
  written.add(file)
  const { __iconData } = await import(path.join(lucide, "icons", `${file}.mjs`))
  const body = __iconData.node.map(([tag, a]) => `<${tag}${attrs(a)}/>`).join("")
  fs.writeFileSync(
    path.join(here, `${file}.svg`),
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>\n`,
  )
}

const rs = `// Written by assets/icons/gen-lucide.mjs: don't edit.

/// The lucide icons the web UI uses, by their lucide-react names (aliases included, as the web UI imports them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
${variants.map(([n]) => `    ${n},`).join("\n")}
}

impl Icon {
    /// Every icon, in the enum's order.
    pub const ALL: &[Icon] = &[
${variants.map(([n]) => `        Icon::${n},`).join("\n")}
    ];

    /// Its SVG in the asset source.
    pub fn path(self) -> &'static str {
        match self {
${variants.map(([n, f]) => `            Icon::${n} => "icons/${f}.svg",`).join("\n")}
        }
    }
}
`
fs.writeFileSync(path.join(here, "../../src/icons.rs"), rs)

// The same list for the React gallery (apps/web/src/gallery), which draws them in the same order.
const ts = `// Written by rust/widgets/assets/icons/gen-lucide.mjs: don't edit. The lucide icons the web UI uses, in the order of
// huntaway-widgets' \`Icon::ALL\`, for the gallery.
import {
${variants.map(([n]) => `  ${n},`).join("\n")}
} from "lucide-react"

/** Each with its name (aliases of one icon are each drawn). */
export const ICONS = [
${variants.map(([n]) => `  ["${n}", ${n}],`).join("\n")}
] as const
`
fs.writeFileSync(path.join(web, "src/gallery/icons.ts"), ts)
console.log(`${variants.length} names, ${written.size} icons`)
