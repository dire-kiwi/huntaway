// Screenshots the React app's inputs (inputs.html, on the web build's stylesheet) and huntaway-editor's (rust/web's
// ?page=inputs) in every state, with scripts/ui-compare.mjs, and prints the mismatch of each.
//
//   pnpm build && rust/web/build.sh && node rust/editor/parity/compare.mjs [--out <dir>] [state…]
//
// It serves the repository on a free port on 127.0.0.1 (apps/web/dist's /assets/ at /assets/, where its stylesheet
// looks for its fonts). The shots go to <out>/<state>/{a,b,diff}.png (default $TMPDIR/inputs-compare).
import { spawn } from "node:child_process"
import fs from "node:fs"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const args = process.argv.slice(2)
let out = path.join(process.env.TMPDIR || os.tmpdir(), "inputs-compare")
const states = []
for (let i = 0; i < args.length; i++) {
  if (args[i] === "--out") out = args[++i]
  else states.push(args[i])
}
if (!states.length) {
  states.push("empty", "text", "completion")
  for (const n of [0, 1, 2, 3, 4]) states.push(`focus-${n}`, `select-${n}`)
}

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".css": "text/css", ".woff2": "font/woff2" }
const server = http.createServer((req, res) => {
  let rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "")
  if (rel.startsWith("assets/")) rel = `apps/web/dist/${rel}`
  const file = path.resolve(root, rel)
  if (!file.startsWith(root) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
    res.writeHead(404).end()
    return
  }
  res.writeHead(200, { "content-type": TYPES[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store" })
  fs.createReadStream(file).pipe(res)
})
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
const base = `http://127.0.0.1:${server.address().port}`

/** Runs a command; answers its exit status and output. */
function run(cmd, argv) {
  return new Promise((resolve) => {
    const child = spawn(cmd, argv)
    let stdout = ""
    let stderr = ""
    child.stdout.on("data", (d) => (stdout += d))
    child.stderr.on("data", (d) => (stderr += d))
    child.on("close", (status) => resolve({ status, stdout, stderr }))
  })
}

const rows = []
for (const state of states) {
  const dir = path.join(out, state)
  // Not spawnSync: this process serves the pages while it runs.
  const r = await run(
    process.execPath,
    [
      path.join(root, "scripts/ui-compare.mjs"),
      "--a",
      `${base}/rust/editor/parity/inputs.html?state=${state}`,
      "--b",
      `${base}/rust/web/dist/index.html?page=inputs&state=${state}`,
      "--size",
      "760x460",
      "--out",
      dir,
    ],
  )
  const all = /mismatch: ([\d.]+%)/.exec(r.stdout)?.[1] ?? "?"
  const outside = /outside text and icons: ([\d.]+%)/.exec(r.stdout)?.[1] ?? "?"
  if (r.status !== 0) process.stderr.write(r.stdout + r.stderr)
  rows.push([state, all, outside])
  console.log(`${state.padEnd(12)} ${all.padStart(7)}  (outside text and icons ${outside})  ${dir}`)
}
server.close()
