// Stand-in `ssh` for SSH link tests (`HUNTAWAY_SSH_BIN`).
import { spawn } from "node:child_process"
import { createConnection, createServer } from "node:net"
import { appendJson } from "./lib.ts"

const args = process.argv.slice(2)
appendJson(process.env.FAKE_SSH_LOG, args)

const withValue = new Set(["-i", "-o", "-p", "-L", "-R", "-l", "-F", "-J"])
let forward: string | undefined
const words: Array<string> = []
for (let i = 0; i < args.length; i++) {
  const arg = args[i] ?? ""
  if (withValue.has(arg)) {
    if (arg === "-L") forward = args[i + 1]
    i++
  } else if (!arg.startsWith("-")) words.push(arg)
}
const [target, ...command] = words

if (process.env.FAKE_SSH_REFUSE) {
  process.stderr.write(`${target}: Permission denied (publickey).\n`)
  process.exit(255)
}

if (forward !== undefined) {
  const [, local, , remote] = forward.split(":")
  createServer((socket) => {
    const upstream = createConnection(Number(remote), "127.0.0.1")
    socket.pipe(upstream)
    upstream.pipe(socket)
    const end = () => {
      socket.destroy()
      upstream.destroy()
    }
    socket.on("error", end).on("close", end)
    upstream.on("error", end).on("close", end)
  }).listen(Number(local), "127.0.0.1")
} else {
  const launcher = new URL("../../../apps/server/bin/huntaway", import.meta.url).pathname
  spawn(launcher, ["ssh-host", "--port", process.env.FAKE_SSH_PORT ?? "7879", "--data-dir", process.env.FAKE_SSH_DATA_DIR ?? ""], {
    stdio: "inherit",
    env: { ...process.env, SSH_ORIGINAL_COMMAND: command.join(" ") },
  }).on("exit", (code) => process.exit(code ?? 1))
}
