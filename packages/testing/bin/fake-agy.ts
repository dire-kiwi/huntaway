// A stand-in for Antigravity (`agy acp`) as the board asks it for an image (HE-148; apps/server/src/images/ImageModel.ts
// and the Rust host's rust/mcp/src/images/model.rs, each through its own `acp-run`), without a model or an account. Plain
// Node: it stands in for an outside program. fake-acp.ts is the one that plays it as a task's agent.
//
// It answers `initialize`, `session/new` and `session/prompt`, and exits when its stdin ends. A turn writes one image
// where Antigravity keeps a conversation's, <home>/antigravity-cli/brain/<session id>/image_<n>.jpg (home: $GEMINI_HOME,
// else $HOME/.gemini, which must be a test's own folder), and replies with a link to it. The image's bytes are a JPEG's
// first four and "made"; asked to edit one ("Edit the image at <path> with"), "edited " and that file's bytes, so a test
// sees it was given the source. Markers in the prompt's text:
//   fake-refuse       no image: the reply is "I would rather not."
//   fake-not-image    a text file named as an image
//   fake-two          a newer image besides the one the reply names
//   fake-fail         the prompt is answered with an error ("out of quota")
// A file named `signed-out` in the home has `session/new` refused with -32000 "Authentication required".
import { randomUUID } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, utimesSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { createInterface } from "node:readline"

type Json = Record<string, unknown>

const env = process.env
const home = env["GEMINI_HOME"] ?? join(env["HOME"] ?? "/nonexistent", ".gemini")
const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)
const field = (v: unknown, name: string): unknown => (isObject(v) ? v[name] : undefined)
const str = (v: unknown): string => (typeof v === "string" ? v : "")
const send = (v: Json): void => {
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...v })}\n`)
}

let session = ""
let images = 0

const image = (bytes: Uint8Array): string => {
  const brain = join(home, "antigravity-cli", "brain", session)
  mkdirSync(brain, { recursive: true })
  const path = join(brain, `image_${++images}.jpg`)
  writeFileSync(path, bytes)
  return path
}
const jpeg = (...rest: ReadonlyArray<Uint8Array>) => Buffer.concat([Buffer.from([0xff, 0xd8, 0xff, 0xe0]), ...rest])

/** What a turn comes to: its reply, or why it failed. */
const turn = (prompt: string): { readonly reply: string } | { readonly error: string } => {
  if (prompt.includes("fake-fail")) return { error: "out of quota" }
  if (prompt.includes("fake-refuse")) return { reply: "I would rather not." }
  const source = /Edit the image at (.*) with your image generation tool/u.exec(prompt)?.[1]
  const path = image(
    prompt.includes("fake-not-image")
      ? Buffer.from("not an image")
      : source === undefined
        ? jpeg(Buffer.from("made"))
        : jpeg(Buffer.from("edited "), readFileSync(source)),
  )
  if (prompt.includes("fake-two")) {
    const later = new Date(Date.now() + 60_000)
    utimesSync(image(jpeg(Buffer.from("another"))), later, later)
  }
  return { reply: `Here it is: [image](file://${path})` }
}

const answer = (id: unknown, method: unknown, params: unknown): void => {
  if (method === "initialize") return send({ id, result: { protocolVersion: 1, agentCapabilities: {}, authMethods: [] } })
  if (method === "session/new") {
    if (existsSync(join(home, "signed-out"))) return send({ id, error: { code: -32000, message: "Authentication required" } })
    session = randomUUID()
    return send({ id, result: { sessionId: session } })
  }
  if (method === "session/prompt") {
    const parts = field(params, "prompt")
    const text = (Array.isArray(parts) ? parts : []).map((p) => str(field(p, "text"))).join("\n")
    const out = turn(text)
    if ("error" in out) return send({ id, error: { code: -32603, message: out.error } })
    send({
      method: "session/update",
      params: { sessionId: session, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: out.reply } } },
    })
    return send({ id, result: { stopReason: "end_turn" } })
  }
  if (id !== undefined) send({ id, error: { code: -32601, message: `Method not found: ${str(method)}` } })
}

createInterface({ input: process.stdin }).on("line", (line) => {
  let m: unknown
  try {
    m = JSON.parse(line)
  } catch {
    return
  }
  if (field(m, "method") !== undefined) answer(field(m, "id"), field(m, "method"), field(m, "params"))
})
