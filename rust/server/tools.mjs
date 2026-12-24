// Writes what the board's MCP servers tell agents of their tools (their names, descriptions and arguments, and who may
// use which), from apps/server, for the Rust server: src/mcp/tools.json, and src/browser/preview.html. Run it after
// changing a tool there:
//
//   node rust/server/tools.mjs            writes it
//   node rust/server/tools.mjs --check    exits 1 when it is out of date
import { existsSync, readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = (path) => fileURLToPath(new URL(path, import.meta.url))
const from = createRequire(here("../../apps/server/package.json"))
const { Context } = await import(pathToFileURL(from.resolve("effect")).href)
const { Tool } = await import(pathToFileURL(from.resolve("effect/ai")).href)
const source = (path) => import(new URL(`../../apps/server/src/${path}.ts`, import.meta.url).href)

const T = await source("mcp/tool")
const S = await source("mcp/McpServers")
const { BOARD_TOOLS } = await import(pathToFileURL(from.resolve("@huntaway/shared")).href)

const BOARD = [
  "questions",
  "connections",
  "tracking",
  "wait",
  "projects",
  "tasks",
  "pens",
  "suggestions",
  "a2ui",
  "review",
  "learning",
  "automations",
  "workflows",
]
const MODULES = {
  huntaway: [...BOARD.map((name) => `mcp/tools/${name}`), "browser/HtmlRender"],
  gh: ["mcp/tools/gh"],
  desktop: ["desktop/DesktopTools"],
  spaces: ["spaces/SpacesTools"],
  browser: ["browser/BrowserTools"],
  images: ["images/ImageTools"],
  settings: ["mcp/tools/settingsDefs", "mcp/tools/projects"],
}
// Changes to projects are the settings server's.
const NOT_THE_BOARDS = new Set(["update_project", "create_project"])

const flags = {
  rerunnable: T.Rerunnable,
  reviewers: T.ForReviewers,
  reviewers_only: T.ReviewersOnly,
  learning: T.LearningOnly,
  assistant: T.AssistantOnly,
  planning: T.ForPlanning,
}
const said = (tool) => {
  const { name, description, inputSchema } = T.listed(tool)
  const on = Object.entries(flags).filter(([, key]) => T.annotation(tool, key))
  const approval = T.annotation(tool, T.ApprovalKind)
  return {
    name,
    description,
    inputSchema,
    ...Object.fromEntries(on.map(([flag]) => [flag, true])),
    ...(approval !== null && { approval }),
    ...(Context.get(tool.annotations, Tool.Readonly) && { read_only: true }),
  }
}
const rank = (name) => (BOARD_TOOLS.includes(name) ? BOARD_TOOLS.indexOf(name) : BOARD_TOOLS.length)

const TITLES = { images: "huntaway-images" }
const servers = {}
for (const [server, modules] of Object.entries(MODULES)) {
  const found = new Map()
  for (const path of modules)
    for (const value of Object.values(await source(path)))
      if ((Tool.isUserDefined(value) || Tool.isDynamic(value)) && !found.has(value.name)) found.set(value.name, value)
  const tools = [...found.values()].filter((t) => server !== "huntaway" || !NOT_THE_BOARDS.has(t.name)).map(said)
  if (server === "huntaway") tools.sort((a, b) => rank(a.name) - rank(b.name))
  servers[server] = { title: TITLES[server] ?? S.SERVER_INFO[server].name, instructions: S.SERVER_INFO[server]?.instructions ?? null, tools }
}

// What html_preview loads a page in: the page goes where the mark is, as text of an attribute.
const { previewDocument } = await source("browser/HtmlRender")

const files = {
  "src/mcp/tools.json": `${JSON.stringify(servers, null, 1)}\n`,
  "src/browser/preview.html": `${previewDocument("{{page}}")}\n`,
}
for (const [name, text] of Object.entries(files)) {
  const file = here(name)
  if (!process.argv.includes("--check")) writeFileSync(file, text)
  else if (!existsSync(file) || readFileSync(file, "utf8") !== text) {
    console.error(`rust/server/${name} is out of date: run node rust/server/tools.mjs`)
    process.exit(1)
  }
}
