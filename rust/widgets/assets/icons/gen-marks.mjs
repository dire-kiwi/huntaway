// Writes the web UI's own marks, in black (GPUI draws an SVG as a mask in the element's text colour): agent-codex.svg
// and agent-acp.svg (components/ui/AgentIcon.tsx; agent-claude.svg is Claude's, drawn in its orange), github.svg
// (settings/GithubRepos.tsx) and asana.svg (task/ExternalLinks.tsx, drawn in its #f06a6a). Run from this folder:
// `node gen-marks.mjs`.
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const here = path.dirname(fileURLToPath(import.meta.url))
const src = path.resolve(here, "../../../../apps/web/src/components")
const read = (f) => fs.readFileSync(path.join(src, f), "utf8")

const agents = read("ui/AgentIcon.tsx")
const codex = agents.match(/function CodexMark[\s\S]*?d="([^"]+)"/)[1]
const acp = [...agents.match(/function AcpMark[\s\S]*?<\/svg>/)[0].matchAll(/d="([^"]+)"/g)].map((m) => m[1])
const github = read("settings/GithubRepos.tsx").match(/<svg[\s\S]*?d="([^"]+)"/)[1]
const svg = (box, body) => `<svg xmlns="http://www.w3.org/2000/svg" width="${box}" height="${box}" viewBox="0 0 ${box} ${box}">${body}</svg>\n`

fs.writeFileSync(path.join(here, "agent-codex.svg"), svg(24, `<path fill="#000" fill-rule="evenodd" clip-rule="evenodd" d="${codex}"/>`))
fs.writeFileSync(path.join(here, "agent-acp.svg"), svg(24, acp.map((d) => `<path fill="#000" d="${d}"/>`).join("")))
fs.writeFileSync(path.join(here, "github.svg"), svg(16, `<path fill="#000" d="${github}"/>`))
fs.writeFileSync(
  path.join(here, "asana.svg"),
  svg(
    24,
    ["12 7", "5.4 16.6", "18.6 16.6"]
      .map((c) => c.split(" "))
      .map(([x, y]) => `<circle cx="${x}" cy="${y}" r="4.6" fill="#000"/>`)
      .join(""),
  ),
)
