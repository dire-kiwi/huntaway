#!/usr/bin/env node
// Makes what the screens of a task's details with worktrees show (ui-cases.json's details.*), on a fresh seeded server
// with no agents:
//
//   scripts/test-server.sh --seed --demo --no-agents > $TMPDIR/details-env
//   node scripts/details-seed.mjs $TMPDIR/details-env
//   node scripts/ui-compare.mjs --env $TMPDIR/details-env --cases tests/parity/ui-cases.json --only '^details\.'
//
// In the project Test (TES): TES-1, in review with a worktree that started from the branch `next`, a commit to merge and
// a file that isn't committed; TES-2, not started, which starts from TES-1 (so it lands after it) and has a picture and a
// file attached to its description; TES-3, which merges into TES-2. The first two's ids are written to the env file.
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { picture } from "./pictures.mjs"

const envFile = process.argv[2]
if (!envFile) throw new Error("usage: details-seed.mjs <test-server env file>")
const env = Object.fromEntries([...fs.readFileSync(envFile, "utf8").matchAll(/^(?:export )?(\w+)=(.*)$/gm)].map((m) => [m[1], m[2].replace(/^'(.*)'$/, "$1")]))
const project = env.HUNTAWAY_TEST_PROJECT
if (!project) throw new Error("details-seed.mjs: the server was not started with --seed")
const huntaway = fileURLToPath(new URL("../apps/server/bin/huntaway", import.meta.url))
const rpc = (method, payload) => JSON.parse(execFileSync(huntaway, ["rpc", "--env", envFile, method, JSON.stringify(payload)], { encoding: "utf8" }) || "null")
const git = (dir, ...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@t", ...args])
const task = (fields) => rpc("tasks.create", { task: { project_id: project, ...fields } })

git(env.HUNTAWAY_TEST_REPO, "branch", "next")
const made = task({ title: "Rework the header", status: "in_review", start_from: "next" })
rpc("git.setupWorktree", { id: made.id })
const { worktree_path: tree } = rpc("tasks.get", { id: made.id })
fs.writeFileSync(path.join(tree, "header.css"), "header { height: 48px }\n")
git(tree, "add", "header.css")
git(tree, "commit", "-q", "-m", "The header is 48px high")
fs.writeFileSync(path.join(tree, "notes.txt"), "Try it on a phone.\n")

const upload = (name, data) => rpc("attachments.upload", { name, data })
const shot = upload("sketch.png", picture("barn", "96x64"))
const notes = upload("footer-notes.txt", Buffer.from("Links, then the search.\n").toString("base64"))
const next = task({
  title: "Search in the footer",
  description: `Put the search in the footer, **after** the links.\n\nAttached files:\n- ${shot.path}\n- ${notes.path}`,
  start_from: made.key,
})
task({ title: "Polish the footer", merges_into: next.id })

fs.appendFileSync(envFile, `export HUNTAWAY_TEST_MADE=${made.id}\nexport HUNTAWAY_TEST_NEXT=${next.id}\n`)
console.log(`${made.key} has a worktree, ${next.key} will start from it`)
