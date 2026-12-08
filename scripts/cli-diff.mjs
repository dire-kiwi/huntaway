#!/usr/bin/env node
// The command line of both servers compared (HE-141, R9.3): each case runs `apps/server/bin/huntaway <args>` as the
// TypeScript launcher runs it and again with HUNTAWAY_IMPL=rust (which execs target/debug/huntaway-rs), in a sandbox
// of its own (HOME, XDG folders, the current folder and TMPDIR in a temp folder, no HUNTAWAY_* of the caller's), and
// compares stdout, stderr and the exit code byte for byte. A case may name what is known to differ (`known`), which is
// reported but not counted.
//
//   node scripts/cli-diff.mjs [--only <substring>] [--show]   # exit 1 if any case differs
//
// `rpc` is also run against a TypeScript test server of its own (scripts/test-server.sh --no-agents), so the Rust
// client's answers, errors and exit codes are compared on a real server. Nothing here installs a service, reaches
// Google or GitHub, or touches a live board: `install-service` is only run where it refuses before acting.
import { spawnSync, execFileSync } from "node:child_process"
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..")
const launcher = join(root, "apps/server/bin/huntaway")
const args = process.argv.slice(2)
const only = args.includes("--only") ? args[args.indexOf("--only") + 1] : null
const show = args.includes("--show")

const sandbox = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "cli-diff-"))
const home = join(sandbox, "home")
const cwd = join(sandbox, "cwd")
for (const d of [home, cwd, join(sandbox, "tmp")]) mkdirSync(d, { recursive: true })
const data = join(sandbox, "data")

/** The environment both run in: the caller's PATH and the like, none of its HUNTAWAY_*, a home of its own. */
const baseEnv = () => {
  const env = {}
  for (const [k, v] of Object.entries(process.env)) if (!k.startsWith("HUNTAWAY_") && !k.startsWith("XDG_")) env[k] = v
  return {
    ...env,
    HOME: home,
    XDG_DATA_HOME: join(home, ".local/share"),
    XDG_CONFIG_HOME: join(home, ".config"),
    TMPDIR: join(sandbox, "tmp"),
    NO_COLOR: "1",
  }
}

const run = (impl, argv, extra = {}) => {
  const env = { ...baseEnv(), ...extra }
  if (impl === "rust") env.HUNTAWAY_IMPL = "rust"
  const r = spawnSync(launcher, argv, { cwd, env, encoding: "utf8", timeout: 30_000 })
  return { stdout: r.stdout, stderr: r.stderr, code: r.status ?? `signal ${r.signal}` }
}

// The Rust build the launcher execs.
execFileSync("cargo", ["build", "-q", "-p", "huntaway-server"], { cwd: `${root}/rust`, stdio: "inherit" })

// A board folder both read (`token`): made once, by the TypeScript server.
run("ts", ["token", "--data-dir", data])

/** A dead test server's env file, a far one, and one on a live board's port. */
const envFile = (name, url) => {
  const f = join(sandbox, name)
  writeFileSync(f, `export HUNTAWAY_TEST_URL=${url}\nexport HUNTAWAY_TEST_TOKEN=abc\n`)
  return f
}
const dead = envFile("dead-env", "http://127.0.0.1:9")
const far = envFile("far-env", "http://example.com:9")
const live = envFile("live-env", "http://127.0.0.1:7878")

const help = (c) => [...c, "--help"]
/** Each case: its arguments, extra environment, and what's known to differ. */
const cases = [
  { argv: ["--help"] },
  { argv: ["-h"] },
  { argv: ["--version"] },
  { argv: ["-v"] },
  { argv: ["serve", "--version"] },
  { argv: ["telemetry", "-v"] },
  ...[
    ["serve"],
    ["token"],
    ["rpc"],
    ["ssh-host"],
    ["install-service"],
    ["telemetry"],
    ["telemetry", "init"],
    ["telemetry", "test"],
    ["telemetry", "backfill"],
    ["google-auth"],
    ["import-legacy"],
  ].map((c) => ({ argv: help(c) })),
  { argv: ["--help", "serve"] },
  { argv: ["serve", "--help", "--bogus"] },
  { argv: ["-hv"] },
  { argv: ["-vh"] },
  { argv: ["telemetry"] },
  // Refusals.
  { argv: ["bogus"] },
  { argv: ["srve"] },
  { argv: ["help"] },
  { argv: ["serve", "--bogus"] },
  { argv: ["serve", "-x"] },
  { argv: ["--bogus", "--port", "x"] },
  { argv: ["--port", "abc"] },
  { argv: ["serve", "--port"] },
  { argv: ["serve", "--port", "1.5"] },
  { argv: ["serve", "--porta", "1"] },
  { argv: ["serve", "--hub-tokn", "x"] },
  { argv: ["serve", "--demo", "maybe"] },
  { argv: ["serve", "--demo=maybe"] },
  { argv: ["serve", "--profile"] },
  { argv: ["serve", "--", "a"] },
  { argv: ["serve", "--bogus", "--other"] },
  { argv: ["token", "--data-dir"] },
  { argv: ["token", "--hub", "--hub"] },
  { argv: ["token", "foo"] },
  { argv: ["token", "foo", "bar"] },
  { argv: ["token", "--no-hub=1"] },
  { argv: ["--port", "5", "token"] },
  { argv: ["token", "--port", "5"] },
  { argv: ["telemetry", "bogus"] },
  { argv: ["telemetry", "init", "foo"] },
  { argv: ["import-legacy"] },
  { argv: ["ssh-host", "--port", "x"] },
  { argv: ["ssh-host", "--port", "1.5"] },
  { argv: ["--log-level=bogus", "token"] },
  { argv: ["--completions"] },
  { argv: ["rpc", "--list", "--list"] },
  { argv: ["rpc", "a", "b", "c"] },
  // Commands.
  { argv: ["token", "--data-dir", data] },
  { argv: ["token", "--data-dir", data, "--hub"] },
  { argv: ["token", "--hub", "no", "--data-dir", data] },
  { argv: ["token", "--no-hub", "--data-dir", data] },
  { argv: ["token"], env: { HUNTAWAY_DATA_DIR: data } },
  { argv: ["--log-level", "debug", "token", "--data-dir", data] },
  { argv: ["rpc"] },
  { argv: ["rpc", "--list"] },
  { argv: ["rpc", "nope.x", "--env", dead] },
  { argv: ["rpc", "tasks.get", "{}", "--env", dead] },
  { argv: ["rpc", "tasks.get", "nope", "--env", dead] },
  { argv: ["rpc", "tasks.get", '{"id":5}', "--env", dead] },
  { argv: ["rpc", "host.info", "--env", dead] },
  { argv: ["rpc", "host.info", "{}", "--env", dead] },
  { argv: ["rpc", "public.health", '{"a":1}', "--env", dead] },
  { argv: ["rpc", "host.info", "--env", far] },
  { argv: ["rpc", "host.info", "--env", live] },
  { argv: ["rpc", "host.info", "--env", join(sandbox, "nofile")] },
  { argv: ["rpc", "host.info"] },
  { argv: ["rpc", "host.info"], env: { HUNTAWAY_TEST_ENV: join(sandbox, "none") } },
  { argv: ["ssh-host", "--port", "9", "--data-dir", data], env: { SSH_ORIGINAL_COMMAND: "link" } },
  { argv: ["install-service", "--port", "0"] },
  { argv: ["telemetry", "init"] },
  { argv: ["telemetry", "test"] },
  // The TypeScript also logs the failure with its stack trace on stdout (runMain's report): only the rest is compared.
  { argv: ["google-auth"], ignore: ["stdout"] },
  { argv: ["google-auth", "--client-secret", join(sandbox, "nope.json")], ignore: ["stdout"] },
  {
    argv: ["import-legacy", "--from", join(sandbox, "old"), "--data-dir", join(sandbox, "new")],
    known: "import-legacy isn't ported (docs/plan/rust/05-risks-and-open.md, Q9)",
  },
  { argv: ["--wizard"], known: "--wizard (interactive) isn't ported" },
  { argv: ["--completions", "zsh"], known: "--completions' scripts aren't ported" },
]

// A test server of its own for the rpc cases that reach one (the TypeScript server, no agents).
const serverEnv = join(sandbox, "server-env")
const started = spawnSync(join(root, "scripts/test-server.sh"), ["--seed", "--no-agents"], {
  cwd: root,
  // Its agent config on an empty folder of the sandbox, never this machine's.
  env: { ...process.env, HUNTAWAY_IMPL: "", HUNTAWAY_TEST_OPEN_TOKEN: "0", HUNTAWAY_TEST_CLAUDE_CONFIG: join(sandbox, "claude") },
  encoding: "utf8",
})
if (started.status !== 0) {
  console.error(started.stderr)
  process.exit(1)
}
writeFileSync(serverEnv, started.stdout)
const testData = /HUNTAWAY_TEST_DATA_DIR=(.*)/.exec(started.stdout)?.[1]
cases.push(
  { argv: ["rpc", "public.health", "--env", serverEnv] },
  { argv: ["rpc", "host.info", "--env", serverEnv] },
  { argv: ["rpc", "profiles.list", "--env", serverEnv] },
  { argv: ["rpc", "projects.list", "{}", "--env", serverEnv] },
  { argv: ["rpc", "tasks.get", '{"id":"nope"}', "--env", serverEnv] },
  { argv: ["rpc", "tasks.list", '{"filter":{"_tag":"ByProject","project_id":"nope"}}', "--env", serverEnv] },
  { argv: ["rpc", "host.settings", "--env", serverEnv] },
  { argv: ["rpc", "tasks.delete", '{"id":"nope"}', "--env", serverEnv] },
  { argv: ["rpc", "host.info", "--env", testData] },
)

let differ = 0
let same = 0
let known = 0
try {
  for (const c of cases) {
    const name = c.argv.map((a) => a.replace(sandbox, "<sandbox>")).join(" ") + (c.env ? ` (${Object.keys(c.env).join(", ")})` : "")
    if (only !== null && !name.includes(only)) continue
    const ts = run("ts", c.argv, c.env)
    const rs = run("rust", c.argv, c.env)
    const [a, b] = [ts, rs]
    const keys = ["code", "stdout", "stderr"].filter((k) => !(c.ignore ?? []).includes(k))
    const equal = keys.every((k) => a[k] === b[k])
    if (equal) {
      same++
      if (show) console.log(`same    ${name}`)
      continue
    }
    if (c.known) {
      known++
      console.log(`known   ${name}: ${c.known}`)
      continue
    }
    differ++
    console.log(`DIFFER  ${name}`)
    for (const k of keys) {
      if (a[k] === b[k]) continue
      console.log(`  ${k}:\n    ts:   ${JSON.stringify(a[k]).slice(0, 600)}\n    rust: ${JSON.stringify(b[k]).slice(0, 600)}`)
    }
  }
} finally {
  spawnSync(join(root, "scripts/test-server.sh"), ["stop", testData], { cwd: root, encoding: "utf8" })
  rmSync(sandbox, { recursive: true, force: true })
}
console.log(`\n${same} same, ${differ} differ, ${known} known to differ`)
process.exit(differ === 0 ? 0 : 1)
