#!/usr/bin/env node
// Makes what the generated images' screens of ui-cases.json show (HE-148: images.*), on a fresh seeded server with no
// agents:
//
//   scripts/test-server.sh --seed --demo --no-agents > $TMPDIR/images-env
//   node tests/parity/images-seed.mjs $TMPDIR/images-env
//   node scripts/ui-compare.mjs --env $TMPDIR/images-env --cases tests/parity/ui-cases.json --only '^images\.'
//
// The project Test (TES) gets two tasks in review: TES-1 "Draw the farm", with four images (one of them off it) and a
// thread that generated one, edited it and failed at a third, and TES-2 "Icons for the gate". The gallery has the images
// of both, one of a deleted task and one whose file is gone. The project Empty (EMP) has none: its id is written to the
// env file as HUNTAWAY_TEST_EMPTY_PROJECT. Only an agent's call makes an image, so each is put in as the server keeps
// one: an attachment and a row of the test server's own database. The pictures are pictures.mjs's: no image model runs.
// An image still being generated is thread-seed.sh's (thread.image).
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath } from "node:url"
import { seedThread } from "../../apps/web/tests/ui/threads.mjs"
import { picture } from "./pictures.mjs"

const envFile = process.argv[2]
if (!envFile) throw new Error("usage: images-seed.mjs <test-server env file>")
const env = Object.fromEntries(
  [...fs.readFileSync(envFile, "utf8").matchAll(/^(?:export )?(\w+)=(.*)$/gm)].map((m) => [m[1], m[2].replace(/^'(.*)'$/, "$1")]),
)
const project = env.HUNTAWAY_TEST_PROJECT
if (!project) throw new Error("images-seed.mjs: the server was not started with --seed")
const dataDir = env.HUNTAWAY_TEST_DATA_DIR
const huntaway = fileURLToPath(new URL("../../apps/server/bin/huntaway", import.meta.url))
const rpc = (method, payload) => JSON.parse(execFileSync(huntaway, ["rpc", "--env", envFile, method, JSON.stringify(payload)], { encoding: "utf8" }) || "null")

/** Keeps a picture as an attachment, as the server's own store does (a PNG is too long for a command line). */
function keep(name, data) {
  const id = [...name].reduce((n, c) => (n * 31n + BigInt(c.codePointAt(0))) % (1n << 128n), 7n).toString(16).padStart(32, "0")
  const file = path.join(dataDir, "attachments", id, name)
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, Buffer.from(data, "base64"))
  return { id, name, path: file, size: fs.statSync(file).size }
}

const db = new DatabaseSync(path.join(dataDir, "board.db"))
db.exec("PRAGMA busy_timeout = 10000")
const row = db.prepare(
  "INSERT INTO project_images (id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
)
let hours = 0
/** An image `task` generated, each an hour older than the one before. */
function image(task, title, prompt, drawn, size, ratio, attached = true) {
  const kept = keep(`${title.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-")}.png`, picture(drawn, size))
  const at = new Date(Date.now() - ++hours * 3_600_000 - 60_000).toISOString()
  row.run(kept.id, project, task?.id ?? null, attached ? 1 : 0, title, prompt, ratio, kept.name, kept.size, at)
  return kept
}

const task = (title) => rpc("tasks.create", { task: { project_id: project, title, status: "in_review" } })
const farm = task("Draw the farm")
const icons = task("Icons for the gate")

const BARN = "A red barn on a green hill under a clear sky, flat colours, no text"
const snowy = image(farm, "Snowy barn", "The same barn with snow falling, the hills white", "snow", "1024x1024", null)
const barn = image(farm, "Barn", BARN, "barn", "1024x1024", "1:1")
image(icons, "Field gate", "A white field gate, seen from the road\n\nFor the empty column's picture", "gate", "896x1200", "3:4")
image(farm, "Barn at dusk, for the header of the settings page", "The barn at dusk, wide, with room for a title at its left", "dusk", "1376x768", "16:9")
image(farm, "Draft of the barn", "A barn", "dusk", "1024x1024", "1:1", false)
image(null, "Old gate", "A gate", "gate", "1024x1024", "1:1", false)
const gone = image(icons, "Lost gate", "A gate nobody can find", "gate", "64x64", "1:1", false)
fs.rmSync(gone.path)
db.close()

const at = (n) => new Date(Date.UTC(2026, 10, 1, 9, 0, n)).toISOString()
const call = (n, name, input, result, status = "completed") => ({
  id: `toolu_${n}`,
  type: "tool_call",
  name,
  kind: "mcp",
  server: "images",
  input,
  status,
  result: { content: result, ...(status === "failed" && { is_error: true }) },
  created_at: at(n),
})
const made = (kept) => `[image]\nImage ${kept.id} is in the project's gallery.\n(Kept as ${kept.path}.)`
seedThread({ dataDir }, farm, [
  { id: "legacy:1", type: "user_message", text: "Draw a barn for the empty state, then one in the snow.", created_at: at(1) },
  call(2, "list_images", {}, "No images yet."),
  call(3, "generate_image", { title: "Barn", prompt: BARN, aspect_ratio: "1:1" }, made(barn)),
  call(4, "generate_image", { title: "Barn with a dog", prompt: "The barn, with a sheepdog" }, "Antigravity made no image.", "failed"),
  call(5, "edit_image", { id: barn.id, title: "Snowy barn", prompt: "The same barn with snow falling, the hills white" }, made(snowy)),
  { id: "legacy:6:0", type: "assistant_message", text: "Both barns are in the gallery.", created_at: at(6) },
])

const profile = rpc("projects.get", { id: project }).profile_id
const repo = path.join(dataDir, "empty-repo")
execFileSync("git", ["init", "-q", "-b", "main", repo])
execFileSync("git", ["-C", repo, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "Start"])
const empty = rpc("projects.create", { project: { profile_id: profile, name: "Empty", key: "EMP", repo_path: repo } })
fs.appendFileSync(envFile, `export HUNTAWAY_TEST_EMPTY_PROJECT=${empty.id}\nexport HUNTAWAY_TEST_FARM=${farm.id}\n`)
console.log(`${farm.key} and ${icons.key} have ${hours} images between them, ${empty.key} none`)
