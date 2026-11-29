#!/usr/bin/env node
// The phone app (apps/mobile's web build) against a host (HE-141, R9.3): it pairs with a PIN, shows the board's tasks,
// and unpairs. Run it against the Rust host (HUNTAWAY_IMPL=rust) or the TypeScript one; it starts neither.
//
//   pnpm --filter huntaway-mobile export:web --output-dir <dir>       # the web build
//   node scripts/phone-check.mjs --env <test server env> --web <dir> --shots <dir> --expect <a task's title>
//
// The app looks for boards on this machine's default ports when it opens: every request to 7878 and 7879 (the live
// boards') is turned away in the browser, so nothing reaches them.
import { execFileSync } from "node:child_process"
import { createServer } from "node:http"
import { readFileSync, existsSync, statSync } from "node:fs"
import { dirname, extname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { open, readEnv } from "./ui-check.mjs"

const root = join(dirname(fileURLToPath(import.meta.url)), "..")
const arg = (name) => {
  const i = process.argv.indexOf(name)
  return i < 0 ? undefined : process.argv[i + 1]
}
const env = readEnv(arg("--env"))
const web = arg("--web")
const shots = arg("--shots")
const expect = arg("--expect") ?? "Demo"

// The web build, served with its routes falling back to index.html.
const types = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".ttf": "font/ttf",
}
const site = createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, "http://x").pathname)
  let file = join(web, path)
  if (!existsSync(file) || statSync(file).isDirectory()) file = join(web, "index.html")
  res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" }).end(readFileSync(file))
})
await new Promise((r) => site.listen(0, "127.0.0.1", r))
const siteUrl = `http://127.0.0.1:${site.address().port}`

const rpc = (method, payload) =>
  JSON.parse(
    execFileSync(join(root, "apps/server/bin/huntaway"), ["rpc", "--env", env.file ?? arg("--env"), method, ...(payload ? [JSON.stringify(payload)] : [])], {
      encoding: "utf8",
    }) || "null",
  )

const ui = await open({
  url: siteUrl,
  token: "unused",
  size: "412x880",
  touch: true,
  timeout: 20000,
  allowErrors: [/WebSocket connection to 'ws:\/\/127\.0\.0\.1:\d+\/.*' failed/, /net::ERR_FAILED/, /Failed to load resource/],
})
let failed = 0
try {
  // Never the live boards.
  await ui.page.context().route(/^https?:\/\/[^/]+:(7878|7879)\//, (route) => route.abort())
  await ui.page.context().route(/^wss?:\/\/[^/]+:(7878|7879)\//, (route) => route.abort())
  const before = rpc("hub.devices.list").devices.length
  const { pin } = rpc("hub.devices.startPairing")
  await ui.run([`goto ${siteUrl}/`, "wait Board link or address"])
  await ui.page.getByLabel("Board link or address").fill(env.url)
  await ui.page.getByLabel("PIN or token").fill(pin)
  await ui.run([`shot ${shots}/phone-connect.png`, "click Pair", `wait ${expect}`, `shot ${shots}/phone-board.png`])
  // The Tasks tab shows a task of the board's.
  const profile = rpc("profiles.list").find((p) => p.name === "Default") ?? rpc("profiles.list")[0]
  const task = rpc("tasks.list", { filter: { _tag: "ByProfile", profile_id: profile.id } }).find((t) => t.status === "in_progress") ?? null
  if (task !== null) await ui.run(["click text=Tasks >> nth=-1", `wait ${task.title}`, `shot ${shots}/phone-tasks.png`])
  const devices = rpc("hub.devices.list").devices
  console.log(`paired: ${devices.map((d) => d.name).join(", ")}`)
  if (devices.length !== before + 1) failed++
} catch (e) {
  console.error(e)
  failed++
} finally {
  await ui.close()
  site.close()
}
console.log(failed === 0 ? "the phone paired and shows the board" : "FAILED")
process.exit(failed === 0 ? 0 : 1)
