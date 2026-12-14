import { spawnSync } from "node:child_process"
import { randomUUID } from "node:crypto"
import { appendFileSync, readFileSync } from "node:fs"
import { createInterface } from "node:readline"

export type Json = Record<string, unknown>

export const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)
export const field = (v: unknown, name: string): unknown => (isObject(v) ? v[name] : undefined)
export const str = (v: unknown): string => (typeof v === "string" ? v : "")
export const list = (v: unknown): Array<unknown> => (Array.isArray(v) ? [...v] : [])
export const parse = (line: string): unknown => {
  try {
    return JSON.parse(line)
  } catch {
    return undefined
  }
}
export const readJson = (path: string): unknown => {
  try {
    return JSON.parse(readFileSync(path, "utf8"))
  } catch {
    return undefined
  }
}
export const opt = (args: ReadonlyArray<string>, name: string): string | null => {
  const at = args.indexOf(name)
  return at >= 0 && at + 1 < args.length ? (args[at + 1] ?? null) : null
}
export const hex = (n = 12) => randomUUID().replaceAll("-", "").slice(0, n)
export const sleep = (seconds: number) => new Promise<void>((done) => setTimeout(done, seconds * 1000))
export const emit = (v: Json) => {
  process.stdout.write(`${JSON.stringify(v)}\n`)
}
export const emitRpc = (v: Json) => emit({ jsonrpc: "2.0", ...v })
export const appendJson = (file: string | undefined, v: unknown) => {
  if (file) appendFileSync(file, `${JSON.stringify(v)}\n`)
}
export const exitClean = (code = 0) =>
  new Promise<never>(() => {
    process.stdout.write("", () => process.exit(code))
  })
export const onJsonLines = (onMsg: (m: Json) => void, onClose?: () => void) => {
  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity })
  rl.on("line", (line) => {
    const m = parse(line)
    if (isObject(m)) onMsg(m)
  })
  rl.on("close", () => {
    onClose?.()
    process.stdout.write("", () => process.exit(0))
  })
}
export const mcpResultText = (m: unknown): string => {
  const err = field(m, "error")
  if (err !== undefined) return `error: ${str(field(err, "message"))}`
  return list(field(field(m, "result"), "content"))
    .map((c) => str(field(c, "text")))
    .join("\n")
}
export const gitFake = (args: ReadonlyArray<string>) => {
  const r = spawnSync("git", ["-c", "user.name=fake", "-c", "user.email=fake@example.com", ...args], { encoding: "utf8" })
  return { ok: r.status === 0, out: `${r.stdout ?? ""}${r.stderr ?? ""}`.trim().slice(0, 300), stderr: (r.stderr ?? "").trim().slice(0, 200) }
}
export const fakeCommit = () => {
  const r = gitFake(["commit", "-q", "--allow-empty", "--no-verify", "-m", "fake work"])
  return r.ok ? "committed fake work" : `couldn't commit: ${r.stderr}`
}
