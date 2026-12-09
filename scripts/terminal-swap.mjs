#!/usr/bin/env node
// A task's terminal across a switch of host on one data folder (HE-141 R7.1; docs/plan/rust/03-testing.md, Folder):
// the sessions are the data folder's own tmux server's (`<data dir>/tmux.sock`, named `ia-<task>`), so a terminal one
// host started is the other's after it.
//
//   node scripts/terminal-swap.mjs [--keep]
//
// 1. A TypeScript test server (`--demo --no-agents`) opens DEMO-3's terminal and types into it.
// 2. It is stopped by its PID (its folder and tmux server kept), and the Rust server (target/debug/huntaway-rs, built
//    first) is started on the same folder and port (`test-server.sh restart` with the launch's program changed): the
//    session is running, attaching it shows what the TypeScript host's shell printed, and it is typed into again.
// 3. The same back: the TypeScript server on the folder the Rust one ran on attaches the session, sees what the Rust
//    host's shell printed, and ends it (the socket closed 1000).
//
// Exits 1 when a step fails. The server is stopped and its folder (and tmux server) removed with test-server.sh stop,
// unless --keep.
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const testServer = path.join(root, "scripts/test-server.sh")
const tsBin = path.join(root, "apps/server/bin/huntaway")
const rustBin = path.join(root, "target/debug/huntaway-rs")
const PATIENCE = 20_000
const keep = process.argv.includes("--keep")

const envOf = (text) => Object.fromEntries([...text.matchAll(/^export (\w+)=(.*)$/gmu)].map((m) => [m[1], m[2]]))

let env = null
const fail = (why) => {
  console.error(`FAIL ${why}`)
  process.exitCode = 1
  throw new Error(why)
}

/** One RPC over HTTP to the running server: its value, or a failure. */
const rpc = async (tag, payload) => {
  const line = JSON.stringify({ _tag: "Request", id: "1", tag, payload, headers: [["authorization", `Bearer ${env.HUNTAWAY_TEST_TOKEN}`]] })
  const post = () => fetch(`${env.HUNTAWAY_TEST_URL}/api/rpc`, { method: "POST", body: `${line}\n` })
  // After a switch, fetch's pool may still hold a connection to the host that was stopped on this port: once more.
  const res = await post().catch(post)
  const exit = JSON.parse((await res.text()).split("\n")[0]).exit
  if (exit._tag !== "Success") fail(`${tag}: ${JSON.stringify(exit)}`)
  return exit.value
}

/** The task's terminal on the running server: what it has printed so far, typing, and its close. */
const attach = async (task) => {
  const { ticket } = await rpc("terminal.open", { task_id: task })
  const ws = new WebSocket(`${env.HUNTAWAY_TEST_URL.replace(/^http/u, "ws")}/api/terminal/${ticket}?cols=200&rows=40`)
  ws.binaryType = "arraybuffer"
  const t = { ws, seen: "", ready: false, closed: null, waiters: [] }
  const wake = () => t.waiters.splice(0).forEach((w) => w())
  ws.addEventListener("message", (e) => {
    if (typeof e.data === "string") {
      if (JSON.parse(e.data).type === "ready") t.ready = true
    } else t.seen += new TextDecoder().decode(e.data)
    wake()
  })
  ws.addEventListener("close", (e) => {
    t.closed = { code: e.code, reason: e.reason }
    wake()
  })
  t.until = (what, test) =>
    new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`no ${what} within ${PATIENCE} ms; seen: ${JSON.stringify(t.seen.slice(-400))}`)), PATIENCE)
      const look = () => {
        if (test()) {
          clearTimeout(timer)
          resolve()
        } else t.waiters.push(look)
      }
      look()
    })
  t.type = (text) => ws.send(new TextEncoder().encode(text))
  await t.until("ready", () => t.ready)
  return t
}

/** Stop the server by its PID, keeping its folder, and start `bin` on the same folder and port. */
const swapTo = (bin, name) => {
  const dir = env.HUNTAWAY_TEST_DATA_DIR
  const launch = path.join(dir, "launch")
  // `--demo` stays: either host makes the demo board only on a folder with no profiles.
  const text = fs.readFileSync(launch, "utf8").replace(/^declare -- bin=.*$/mu, `declare -- bin=${JSON.stringify(bin)}`)
  fs.writeFileSync(launch, text)
  env = envOf(execFileSync(testServer, ["restart", dir], { encoding: "utf8" }))
  console.log(`${name} host on ${env.HUNTAWAY_TEST_URL} (${dir})`)
}

const hasTmux = (() => {
  try {
    execFileSync("tmux", ["-V"])
    return true
  } catch {
    return false
  }
})()

if (!hasTmux) {
  console.log("skipped: tmux isn't installed")
} else {
  execFileSync("cargo", ["build", "-q", "-p", "huntaway-server"], { cwd: `${root}/rust`, stdio: "inherit" })
  env = envOf(execFileSync(testServer, ["--demo", "--no-agents"], { encoding: "utf8" }))
  console.log(`TypeScript host on ${env.HUNTAWAY_TEST_URL} (${env.HUNTAWAY_TEST_DATA_DIR})`)
  try {
    const task = (await rpc("tasks.get", { id: "DEMO-3" })).id
    // 1. The TypeScript host makes the session.
    const ts = await attach(task)
    ts.type("echo swap-$((6*7))-ts\r")
    await ts.until("the TypeScript host's echo", () => ts.seen.includes("swap-42-ts"))
    ts.ws.close()
    if (!(await rpc("terminal.status", { task_id: task })).running) fail("the TypeScript host's session isn't running")

    // 2. The Rust host finds it, attaches it and types into it.
    swapTo(rustBin, "Rust")
    const status = await rpc("terminal.status", { task_id: task })
    if (!status.running) fail(`the Rust host doesn't find the session: ${JSON.stringify(status)}`)
    const rs = await attach(task)
    await rs.until("the TypeScript host's output, repainted", () => rs.seen.includes("swap-42-ts"))
    rs.type("echo swap-$((6*7))-rs\r")
    await rs.until("the Rust host's echo", () => rs.seen.includes("swap-42-rs"))
    rs.ws.close()
    console.log("ok   a session the TypeScript host started is running, attached and typed into on the Rust host")

    // 3. And back: the TypeScript host attaches what the Rust host left, and ends it.
    swapTo(tsBin, "TypeScript")
    const back = await attach(task)
    await back.until("the Rust host's output, repainted", () => back.seen.includes("swap-42-rs"))
    await rpc("terminal.kill", { task_id: task })
    await back.until("the close", () => back.closed !== null)
    if (back.closed.code !== 1000) fail(`closed ${JSON.stringify(back.closed)}, not 1000`)
    if ((await rpc("terminal.status", { task_id: task })).running) fail("the session runs on after terminal.kill")
    console.log("ok   and the TypeScript host attaches the session the Rust host used, and ends it")
  } catch (e) {
    if (process.exitCode !== 1) console.error(`FAIL ${e.message}`)
    process.exitCode = 1
  } finally {
    if (keep) console.log(`kept ${env.HUNTAWAY_TEST_DATA_DIR} (stop it with ${testServer} stop <dir>)`)
    else execFileSync(testServer, ["stop", env.HUNTAWAY_TEST_DATA_DIR], { stdio: "ignore" })
  }
}
