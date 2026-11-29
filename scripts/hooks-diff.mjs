#!/usr/bin/env node
// The hook commands on both hosts (HE-141, R4.5; docs/plan/rust/03-testing.md): each case of tests/parity/hook-cases.json run
// through the TypeScript launcher (`apps/server/bin/huntaway <hook> …`) and through the Rust server's binary
// (`target/debug/huntaway-rs <hook> …`, which `cargo build -p huntaway-server` makes), with the same arguments,
// environment and stdin; their exit codes, stdout and stderr compared byte for byte.
//
//   node scripts/hooks-diff.mjs [--rust <binary>] [--write-golden] [--quiet]
//
// --rust names another binary that takes the hooks as its first argument (default target/debug/huntaway-rs; this
// crate's own binaries are `target/debug/{approval-hook,gh-hook,gh-run}`, taken with --rust-bins). --write-golden
// writes what the TypeScript launcher answered to tests/parity/hooks-golden.json, which rust/hooks/tests/golden.rs
// holds the Rust binaries to without Node. gh-run's cases run against packages/testing's fake gh, a fresh fake GitHub
// for each case. Exits 1 on a difference.

import { spawnSync } from "node:child_process"
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "..")
const parity = join(root, "tests/parity")
const args = process.argv.slice(2)
const opt = (name) => {
  const i = args.indexOf(name)
  return i < 0 ? undefined : args[i + 1]
}
const rust = opt("--rust") ?? join(root, "target/debug/huntaway-rs")
const rustBins = args.includes("--rust-bins")
const quiet = args.includes("--quiet")
const ts = join(root, "apps/server/bin/huntaway")
const fakeGh = join(root, "packages/testing/bin/fake-gh")
const cases = JSON.parse(readFileSync(join(parity, "hook-cases.json"), "utf8"))

/** A fresh fake GitHub: the gh to run, and where gh-run makes its config folders. */
const fakeGitHub = (dir) => {
  const state = join(dir, "github.json")
  writeFileSync(state, JSON.stringify(cases.github))
  const gh = join(dir, "gh")
  writeFileSync(gh, `#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='${state}' exec '${fakeGh}' "$@"\n`)
  chmodSync(gh, 0o755)
  return { HUNTAWAY_GH_BIN: gh, HUNTAWAY_GH_CONFIG_ROOT: join(dir, "gh-account") }
}

const run = (command, c) => {
  const dir = mkdtempSync(join(tmpdir(), "huntaway-hooks-diff-"))
  try {
    const env = { PATH: process.env.PATH, HOME: dir, ...(c.hook === "gh-run" ? fakeGitHub(dir) : {}), ...c.env }
    const [program, ...pre] = command(c.hook)
    const out = spawnSync(program, [...pre, ...(c.args ?? [])], { input: c.stdin ?? "", encoding: "utf8", env })
    return { status: out.status, stdout: out.stdout, stderr: out.stderr }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

const tsCommand = (hook) => [ts, hook]
const rustCommand = (hook) => (rustBins ? [join(dirname(rust), hook)] : [rust, hook])

const golden = []
let same = 0
let differ = 0
for (const c of cases.cases) {
  const a = run(tsCommand, c)
  golden.push({ name: c.name, ...a })
  if (args.includes("--write-golden")) continue
  const b = run(rustCommand, c)
  const diffs = ["status", "stdout", "stderr"].filter((k) => a[k] !== b[k])
  if (diffs.length === 0) {
    same++
    if (!quiet) console.log(`same    ${c.name}`)
    continue
  }
  differ++
  console.log(`DIFFERS ${c.name}`)
  for (const k of diffs) console.log(`  ${k}:\n    ts:   ${JSON.stringify(a[k])}\n    rust: ${JSON.stringify(b[k])}`)
}
if (args.includes("--write-golden")) {
  writeFileSync(join(parity, "hooks-golden.json"), `${JSON.stringify(golden, null, 2)}\n`)
  console.log(`wrote ${golden.length} cases to tests/parity/hooks-golden.json`)
} else {
  console.log(`${same} same, ${differ} differ`)
  process.exitCode = differ > 0 ? 1 : 0
}
