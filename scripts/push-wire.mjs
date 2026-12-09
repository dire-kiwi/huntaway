// Web Push from both hosts to one push service on this machine (HE-141, R7.11): each host subscribes a device of its
// own (fresh P-256 keys, as a browser's) at a recording endpoint here, is made to push the same events, and what
// arrives is decrypted with the device's keys and compared: the headers (`content-encoding`, `ttl`, `urgency`, the
// `topic`'s length, the VAPID `authorization`'s token and key), the body's RFC 8188 header (salt, record size, the
// sender's key), its record's length, and the message. Nothing is sent to a real push service.
//
//   scripts/test-server.sh --seed --no-agents --fake-claude > $TMPDIR/ts-env
//   scripts/test-server.sh --rust --seed --no-agents --fake-claude > $TMPDIR/rs-env
//   node scripts/push-wire.mjs --ts $TMPDIR/ts-env --rust $TMPDIR/rs-env [--run]
//
// The events: a test push (`hub.push.test`), and with --run a task of the seed's project sent a message, whose fake
// agent's run ends: what that pushes (on a `--seed --fake-claude` server). Exits 1 if anything differs.
import { execFile, execFileSync } from "node:child_process"
import { promisify } from "node:util"
import { createDecipheriv, createECDH, createPublicKey, hkdfSync, randomBytes, verify } from "node:crypto"
import { createServer } from "node:http"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "..")
const args = process.argv.slice(2)
const opt = (name) => {
  const i = args.indexOf(name)
  return i === -1 ? null : args[i + 1]
}
const hosts = { ts: opt("--ts"), rust: opt("--rust") }
if (!hosts.ts || !hosts.rust) {
  console.error("usage: push-wire.mjs --ts <env> --rust <env> [--run]")
  process.exit(2)
}
const withRun = args.includes("--run")

// Not execFileSync: the push service here has to answer while a call waits for it.
const run = promisify(execFile)
const rpc = async (env, method, payload) => {
  const out = (await run(join(root, "apps/server/bin/huntaway"), ["rpc", "--env", env, method, JSON.stringify(payload ?? null)], { encoding: "utf8" })).stdout
  return out.trim() === "" ? null : JSON.parse(out)
}
const envOf = (file) =>
  Object.fromEntries(
    execFileSync("bash", ["-c", `. "${file}"; env | grep ^HUNTAWAY_TEST_`], { encoding: "utf8" })
      .trim()
      .split("\n")
      .map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)]),
  )

// ---- the push service: every request kept, by its path's first segment (the host's label) ----
const got = { ts: [], rust: [] }
const waiting = []
const service = createServer((req, res) => {
  const chunks = []
  req.on("data", (c) => chunks.push(c))
  req.on("end", () => {
    const label = (req.url ?? "/").split("/")[1]
    got[label]?.push({ path: req.url, headers: req.headers, body: Buffer.concat(chunks) })
    res.writeHead(201).end()
    for (const w of waiting.splice(0)) w()
  })
})
await new Promise((r) => service.listen(0, "127.0.0.1", r))
const port = service.address().port
const until = (check, ms, what) =>
  new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`timed out waiting for ${what}`)), ms)
    const look = () => (check() ? (clearTimeout(timer), resolve()) : waiting.push(look))
    look()
  })

// ---- a device's keys, and reading what it's pushed (RFC 8291) ----
const device = () => {
  const ecdh = createECDH("prime256v1")
  ecdh.generateKeys()
  return { ecdh, auth: randomBytes(16) }
}
const decrypt = (d, body) => {
  const salt = body.subarray(0, 16)
  const rs = body.readUInt32BE(16)
  const idLen = body[20]
  const asPublic = body.subarray(21, 21 + idLen)
  const record = body.subarray(21 + idLen)
  const secret = d.ecdh.computeSecret(asPublic)
  const uaPublic = d.ecdh.getPublicKey()
  const ikm = Buffer.from(hkdfSync("sha256", secret, d.auth, Buffer.concat([Buffer.from("WebPush: info\0"), uaPublic, asPublic]), 32))
  const cek = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: aes128gcm\0"), 16))
  const nonce = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: nonce\0"), 12))
  const decipher = createDecipheriv("aes-128-gcm", cek, nonce)
  decipher.setAuthTag(record.subarray(record.length - 16))
  const plain = Buffer.concat([decipher.update(record.subarray(0, record.length - 16)), decipher.final()])
  let end = plain.length
  while (end > 0 && plain[end - 1] === 0) end--
  if (plain[end - 1] !== 2) throw new Error("no last record's delimiter")
  return { rs, idLen, recordLength: record.length, text: plain.subarray(0, end - 1).toString("utf8") }
}
const b64json = (s) => JSON.parse(Buffer.from(s, "base64url").toString("utf8"))

/** What a push is, with what each host may differ in (ids, its key, the time) made the same. */
const shape = (label, d, g, names) => {
  const { rs, idLen, recordLength, text } = decrypt(d, g.body)
  let message = text
  for (const [from, to] of names) message = message.split(from).join(to)
  const auth = String(g.headers["authorization"] ?? "")
  const m = /^vapid t=([^.]+)\.([^.]+)\.([^.,]+), k=(.+)$/.exec(auth)
  const claims = m ? b64json(m[2]) : null
  let signed = false
  if (m) {
    const k = Buffer.from(m[4], "base64url")
    const key = createPublicKey({
      key: { kty: "EC", crv: "P-256", x: k.subarray(1, 33).toString("base64url"), y: k.subarray(33).toString("base64url") },
      format: "jwk",
    })
    signed = verify("sha256", Buffer.from(`${m[1]}.${m[2]}`), { key, dsaEncoding: "ieee-p1363" }, Buffer.from(m[3], "base64url"))
  }
  return {
    path: g.path.replace(`/${label}/`, "/<host>/"),
    "content-encoding": g.headers["content-encoding"],
    "content-type": g.headers["content-type"],
    ttl: g.headers["ttl"],
    urgency: g.headers["urgency"],
    topic: /^[0-9a-f]{32}$/.test(String(g.headers["topic"])) ? "<32 hex>" : g.headers["topic"],
    jwt: m ? b64json(m[1]) : null,
    claims: claims && { aud: claims.aud, exp: Math.abs(claims.exp - (Date.now() / 1000 + 12 * 3600)) < 300 ? "<now + 12 h>" : claims.exp, sub: claims.sub },
    signed,
    key: m ? Buffer.from(m[4], "base64url").length : null,
    rs,
    idLen,
    // The record is the message, its delimiter and the tag: so long as the message is.
    recordOverMessage: recordLength - Buffer.byteLength(text),
    message: JSON.parse(message),
  }
}

const state = {}
for (const [label, env] of Object.entries(hosts)) {
  const d = device()
  const info = await rpc(env, "hub.push.info")
  const sub = await rpc(env, "hub.push.subscribe", {
    endpoint: `http://127.0.0.1:${port}/${label}/phone`,
    keys: { p256dh: d.ecdh.getPublicKey().toString("base64url"), auth: d.auth.toString("base64url") },
    name: "Parity",
    events: { attention: true, review: true, merge: true, done: true, prompts: "all", replies: true, reports: true },
  })
  const vars = envOf(env)
  const health = await rpc(env, "public.health")
  state[label] = { env, d, sub, info, vars, names: [[health.host_id ?? "", "<host>"]] }
}

let differ = 0
const compare = (what, count) => {
  const [a, b] = ["ts", "rust"].map((label) => got[label].slice(0, count).map((g) => shape(label, state[label].d, g, state[label].names)))
  const ja = JSON.stringify(a, null, 2)
  const jb = JSON.stringify(b, null, 2)
  if (ja === jb) console.log(`same     ${what} (${count} push${count === 1 ? "" : "es"})\n${ja}`)
  else {
    differ++
    console.log(`DIFFERS  ${what}\n  TypeScript: ${ja}\n  Rust:       ${jb}`)
  }
  for (const label of ["ts", "rust"]) got[label].splice(0, count)
}

// A test push.
for (const label of ["ts", "rust"]) await rpc(state[label].env, "hub.push.test", { id: state[label].sub.id })
await until(() => got.ts.length >= 1 && got.rust.length >= 1, 30_000, "the test pushes")
compare("hub.push.test", 1)

if (withRun) {
  // A task of the seed's project, sent a message: its fake agent's run, and what its end pushes.
  for (const label of ["ts", "rust"]) {
    const s = state[label]
    const task = await rpc(s.env, "tasks.create", {
      task: { project_id: s.vars.HUNTAWAY_TEST_PROJECT, title: "Push parity", status: "in_progress", use_worktree: false },
    })
    s.names.push([task.id, "<task>"], [task.key, "<key>"])
    // Pinned, so the TypeScript host's title from the first message doesn't replace it (the Rust host has none yet).
    await rpc(s.env, "tasks.update", { id: task.id, patch: { title_pinned: true } })
    await rpc(s.env, "tasks.send", { id: task.id, text: "Say hello." })
  }
  await until(() => got.ts.length >= 1 && got.rust.length >= 1, 120_000, "the run's pushes")
  // What else either pushes within a few seconds of the first (a review waits out 5 s).
  await new Promise((r) => setTimeout(r, 8000))
  const n = Math.max(got.ts.length, got.rust.length)
  compare("a fake agent's run", n)
}

for (const label of ["ts", "rust"]) await rpc(state[label].env, "hub.push.unsubscribe", { id: state[label].sub.id })
service.close()
console.log(differ === 0 ? "the pushes are the same" : `${differ} differ`)
process.exit(differ === 0 ? 0 : 1)
