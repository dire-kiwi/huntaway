#!/usr/bin/env node
// Every screen of tests/parity/ui-cases.json, each on the server its rows need (HE-141, docs/plan/rust/03-testing.md,
// Screens): the screens are grouped by what makes their data (a screen's `seed`, else its kind), and each group gets a
// fresh test server of its own, its seed run on it, then `ui-compare.mjs --only` its screens. The table of every
// group's screens is <out>/table.md. CI's `compare` job runs a share of the groups on each runner (`--shard`).
//
//   node scripts/ui-compare-all.mjs [--groups a,b] [--shard i/n] [--only <regex>] [--out <dir>] [--list] [ui-compare options]
//
//   --groups a,b   only these groups (`--list` names them, with their screens)
//   --shard i/n    the i-th of n shares of the groups, balanced by their screens
//   --only <re>    only the screens whose name matches (as ui-compare.mjs's)
//   --out <dir>    where each screen's a.png, b.png and diff.png go, and table.md (default $TMPDIR/ui-compare)
//   anything else goes to ui-compare.mjs (--backend webgl, --chromium <path>…)
//
// Every server is a TypeScript test server of this checkout on a fresh data folder (scripts/test-server.sh), never with
// a real agent or CLI: agents off or the fake ones, the fake codex as its `--codex-bin`, packages/testing/bin first on
// PATH (the ACP agent's `fake-acp`, which is the Antigravity CLI too), and its agent config (`--seed`'s) an empty folder. Exits 1 when a screen fails.

import { execFileSync, spawn } from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const huntaway = path.join(root, "apps/server/bin/huntaway")
const fakes = path.join(root, "packages/testing/bin")
const safe = ["--codex-bin", path.join(fakes, "fake-codex")]
const demo = ["--demo", "--no-agents", ...safe]

/**
 * The groups: `match` takes a screen to the group (the first that matches), `start` the test-server.sh flags (or
 * `script`, a script that starts its own server and prints its env), `seed` what runs on it after. A screen's `setup`
 * (RPCs, `<KEY's id>` a task's id) is called before the group's screens.
 */
const GROUPS = [
  { name: "board", match: (s) => !s.seed && (s.name === "board" || s.name.startsWith("board.")), start: demo },
  ...[
    ["stacks", "tests/parity/ui-seed.sh"],
    ["analytics", "tests/parity/analytics-seed.sh"],
    ["usage", "tests/parity/usage-seed.sh"],
    ["push", "tests/parity/push-seed.sh"],
    ["telemetry", "tests/parity/telemetry-seed.sh"],
    ["automations", "tests/parity/automations-seed.sh"],
    ["assistant", "tests/parity/assistant-seed.sh"],
    ["workflows", "tests/parity/workflows-seed.sh"],
    ["background", "tests/parity/ui-seed-background.sh"],
  ].map(([name, seed]) => ({ name, match: (s) => s.seed === seed, start: demo, seed })),
  ...[
    ["code", "tests/parity/ui-seed-code.sh"],
    ["compare", "tests/parity/ui-seed-compare.sh"],
    ["images", "scripts/images-seed.mjs"],
    ["details", "scripts/details-seed.mjs"],
  ].map(([name, seed]) => ({ name, match: (s) => s.seed === seed, start: ["--seed", ...demo], seed })),
  {
    name: "review",
    match: (s) => s.seed === "tests/parity/ui-seed-review.sh",
    start: ["--seed", "--fake-claude", "--fake-gh", ...safe],
    seed: "tests/parity/ui-seed-review.sh",
  },
  {
    name: "spaces",
    match: (s) => s.seed === "tests/parity/spaces-seed.sh",
    spaces: true,
    start: [...demo, "--fake-docker"],
    seed: "tests/parity/spaces-seed.sh",
  },
  // HE-150: an Antigravity config whose command is the seed's stand-in agy.
  {
    name: "usage-groups",
    match: (s) => s.seed === "tests/parity/usage-groups-seed.sh",
    start: ["--demo", "--fake-claude", ...safe],
    seed: "tests/parity/usage-groups-seed.sh",
  },
  { name: "threads", match: (s) => s.name.startsWith("thread."), script: ["scripts/thread-seed.sh", ...safe] },
  {
    name: "learn",
    match: (s) => s.name.startsWith("learn."),
    start: ["--seed", "--fake-claude", ...safe],
    seed: "tests/parity/ui-seed-learning.sh",
  },
  // HE-141: a host's page whose agents run and whose Cua Driver is the fake one.
  { name: "host-desktop", match: (s) => s.name === "settings.host.desktop", start: ["--demo", "--fake-claude", "--fake-desktop", ...safe] },
  // HE-141: a profile with a tint, which the whole board takes on.
  { name: "tint", match: (s) => s.name.startsWith("tint."), start: ["--demo", "--fake-claude", ...safe] },
  // R7.2's dialogs, replayed from their buttons on a server whose agents are the fake one.
  { name: "agents", match: (s) => s.name.startsWith("agents."), start: ["--demo", "--fake-claude", ...safe] },
  // The screens with a `setup` (its RPCs change the demo board: a task's links, computer use with the fake driver).
  { name: "setups", match: (s) => !s.seed && s.setup, start: [...demo, "--fake-desktop"] },
  // The rest are the plain demo board's: tasks, the composer, settings, the guide, the phone's screens.
  { name: "demo", match: (s) => !s.seed, start: demo },
]

function parseArgs(argv) {
  const o = { out: path.join(process.env.TMPDIR || os.tmpdir(), "ui-compare"), groups: null, shard: null, only: null, list: false, pass: [] }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === "--groups") o.groups = argv[++i].split(",")
    else if (a === "--shard") o.shard = argv[++i].split("/").map(Number)
    else if (a === "--only") o.only = new RegExp(argv[++i])
    else if (a === "--out") o.out = path.resolve(argv[++i])
    else if (a === "--list") o.list = true
    else if (a === "--help" || a === "-h") {
      console.log(
        fs
          .readFileSync(fileURLToPath(import.meta.url), "utf8")
          .split("\n")
          .slice(1, 18)
          .join("\n")
          .replaceAll(/^\/\/ ?/gm, ""),
      )
      process.exit(0)
    } else o.pass.push(a)
  }
  return o
}

const o = parseArgs(process.argv.slice(2))
const cases = path.join(root, "tests/parity/ui-cases.json")
const screens = JSON.parse(fs.readFileSync(cases, "utf8")).screens.filter((s) => !o.only || o.only.test(s.name))
const groups = GROUPS
for (const g of groups) g.screens = []
for (const s of screens) {
  const group = groups.find((g) => g.match(s))
  if (!group) throw new Error(`${s.name}: no group takes it (seed ${s.seed}): add one to scripts/ui-compare-all.mjs`)
  group.screens.push(s)
}
let chosen = groups.filter((g) => g.screens.length && (!o.groups || o.groups.includes(g.name)))
if (o.groups) for (const n of o.groups) if (!groups.some((g) => g.name === n)) throw new Error(`no group ${n}`)
if (o.shard) {
  // Greedy by screens, biggest first, onto the share with the fewest so far: each share about as long as the others.
  const [i, n] = o.shard
  const shares = Array.from({ length: n }, () => ({ count: 0, groups: [] }))
  for (const g of chosen.toSorted((a, b) => b.screens.length - a.screens.length)) {
    const least = shares.reduce((a, b) => (b.count < a.count ? b : a))
    least.count += g.screens.length
    least.groups.push(g)
  }
  chosen = shares[i - 1].groups
}
if (o.list) {
  for (const g of chosen) console.log(`${g.name} (${g.screens.length}): ${g.screens.map((s) => s.name).join(" ")}`)
  process.exit(0)
}

fs.mkdirSync(o.out, { recursive: true })
// An agent config with nothing in it, for --seed's "test" config: never this machine's login.
const emptyClaude = fs.mkdtempSync(path.join(os.tmpdir(), "ui-compare-claude-"))
const env = {
  ...process.env,
  PATH: `${fakes}:${process.env.PATH}`,
  HUNTAWAY_TEST_CLAUDE_CONFIG: emptyClaude,
  HUNTAWAY_ANTIGRAVITY_BIN: path.join(fakes, "fake-acp"),
}

const run = (cmd, args, opts = {}) => execFileSync(cmd, args, { cwd: root, env, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], ...opts })
const readEnv = (file) =>
  Object.fromEntries([...fs.readFileSync(file, "utf8").matchAll(/^(?:export )?(\w+)=(.*)$/gm)].map((m) => [m[1], m[2].replace(/^'(.*)'$/, "$1")]))

/**
 * A screen's `setup`: each [method, payload] called on the server, `<KEY's id>` in it put in as that task's id, and
 * `<Name profile's id>` as that profile's.
 */
function setUp(screen, envFile) {
  for (const [method, payload] of screen.setup ?? []) {
    let json = JSON.stringify(payload)
    const rpc = (m, p) => JSON.parse(run(huntaway, ["rpc", "--env", envFile, m, JSON.stringify(p)]))
    for (const [whole, name] of json.matchAll(/<([^<>]+) profile's id>/g))
      json = json.replaceAll(whole, rpc("profiles.list", null).find((p) => p.name === name).id)
    for (const [, key] of json.matchAll(/<([A-Z]+-\d+)'s id>/g)) {
      const project = rpc("profiles.list", null)
        .flatMap((profile) => rpc("projects.list", { profile_id: profile.id }))
        .find((p) => key.startsWith(`${p.key}-`))
      const tasks = rpc("tasks.list", { filter: { _tag: "ByProject", project_id: project.id } })
      json = json.replaceAll(`<${key}'s id>`, tasks.find((t) => t.key === key).id)
    }
    run(huntaway, ["rpc", "--env", envFile, method, json])
  }
}

const tables = []
let failed = false
for (const g of chosen) {
  console.log(`\n### ${g.name}: ${g.screens.length} screens`)
  // The group's env file and (for Spaces) its home, out of <out>, which CI uploads.
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), `ui-compare-${g.name}-`))
  const envFile = path.join(dir, "env")
  let spacesd = null
  let dataDir = null
  try {
    const groupEnv = { ...env }
    if (g.spaces) {
      // A home of its own with a fake Chromium profile, and the fake spacesd every Space's spacesd is.
      const home = path.join(dir, "home")
      run(path.join(root, g.seed), ["home", home])
      spacesd = spawn(process.execPath, [path.join(root, "scripts/fake-spacesd.mjs")], { cwd: root, env, stdio: ["ignore", "pipe", "inherit"] })
      const port = await new Promise((resolve, reject) => {
        let out = ""
        spacesd.stdout.on("data", (d) => {
          out += d
          const m = /port (\d+)/.exec(out)
          if (m) resolve(m[1])
        })
        spacesd.on("exit", () => reject(new Error("fake-spacesd exited")))
      })
      Object.assign(groupEnv, { HOME: home, XDG_CONFIG_HOME: path.join(home, ".config"), HUNTAWAY_FAKE_SPACESD_PORT: port })
    }
    const out = g.script ? run(path.join(root, g.script[0]), g.script.slice(1), { env: groupEnv }) : run(testServer, ["start", ...g.start], { env: groupEnv })
    fs.writeFileSync(envFile, out)
    dataDir = readEnv(envFile).HUNTAWAY_TEST_DATA_DIR
    // The seeds add to the server's own env file (ui-seed-learning.sh's HUNTAWAY_TEST_SUBJECT): the screens read that.
    const serverEnv = readEnv(envFile).HUNTAWAY_TEST_ENV ?? envFile
    if (g.seed) console.log(run(path.join(root, g.seed), [serverEnv]).trim())
    for (const s of g.screens) setUp(s, serverEnv)
    const only = `^(${g.screens.map((s) => s.name.replaceAll(".", "\\.")).join("|")})$`
    const groupOut = path.join(o.out, g.name)
    try {
      execFileSync(process.execPath, ["scripts/ui-compare.mjs", "--env", serverEnv, "--cases", cases, "--only", only, "--out", groupOut, ...o.pass], {
        cwd: root,
        env,
        stdio: "inherit",
      })
    } catch {
      failed = true
    }
    const table = path.join(groupOut, "table.md")
    if (fs.existsSync(table)) tables.push(`### ${g.name}\n\n${fs.readFileSync(table, "utf8")}`)
    else tables.push(`### ${g.name}\n\nno table: ui-compare.mjs failed before it wrote one\n`)
  } catch (e) {
    failed = true
    console.error(`${g.name}: ${e.message}`)
    tables.push(`### ${g.name}\n\nnot run: ${e.message.split("\n")[0]}\n`)
  } finally {
    if (dataDir) {
      try {
        run(testServer, ["stop", dataDir])
      } catch (e) {
        console.error(`${g.name}: stopping its server: ${e.message}`)
      }
    }
    spacesd?.kill()
    fs.rmSync(dir, { recursive: true, force: true })
  }
}
fs.rmSync(emptyClaude, { recursive: true, force: true })
fs.writeFileSync(path.join(o.out, "table.md"), tables.join("\n"))
console.log(`\nwrote ${path.join(o.out, "table.md")}`)
process.exit(failed ? 1 : 0)
