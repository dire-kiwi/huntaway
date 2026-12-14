import * as NodeSocketServer from "@effect/platform-node/NodeSocketServer"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, FileSystem, Option, Path, Schedule, Schema, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { BrowserServerFrame, LinkId } from "@huntaway/contracts"
import { FAKE_SSH, git, systemChrome } from "@huntaway/testing"
import {
  dialIn,
  e2eDataDir,
  HOST_SERVE,
  hostEntry,
  hostsWhen,
  isConnected,
  itLive,
  launcherUrl,
  linkHost,
  live,
  relayedClient,
  relayTicket,
  startBoard,
  startServer,
} from "./helpers.ts"

const decodeFrame = Schema.decodeUnknownOption(Schema.fromJsonString(BrowserServerFrame))
const freePort = Effect.scoped(
  Effect.map(NodeSocketServer.make({ port: 0, host: "127.0.0.1" }), (s) => (s.address._tag === "UnixPathAddress" ? 0 : s.address.port)),
).pipe(Effect.orDie)

const text = <E>(stream: Stream.Stream<Uint8Array, E>) =>
  stream.pipe(
    Stream.decodeText(),
    Stream.runFold(
      () => "",
      (all, chunk) => all + chunk,
    ),
  )
const output = (child: ChildProcessSpawner.ChildProcessHandle) =>
  Effect.all([text(child.stdout), text(child.stderr), child.exitCode], { concurrency: 3 }).pipe(Effect.orDie)

const SshHostLine = Schema.fromJsonString(
  Schema.Struct({ token: Schema.String, started: Schema.Boolean, port: Schema.Int, info: Schema.Struct({ host_id: Schema.String }) }),
)

describe("hosts, whole servers", () => {
  itLive(
    "a hub links a host by URL and token, a client reaches the host's board through the relay, and forgetting the link ends it",
    Effect.gen(function* () {
      const [hub, host] = [yield* startBoard(), yield* startBoard()]
      assert.isTrue(Exit.isFailure(yield* Effect.exit(hub.board("hub.hosts.add", { url: `http://127.0.0.1:${host.port}`, token: "nope" }))))
      assert.strictEqual((yield* hub.board("hub.hosts.list", undefined)).length, 1)

      const added = yield* hub.board("hub.hosts.add", { url: `http://127.0.0.1:${host.port}/`, token: host.token })
      assert.deepStrictEqual([added.id, added.url], [host.id, `http://127.0.0.1:${host.port}`])
      const linked = yield* hostsWhen(hub.board, isConnected(host.id))
      const entry = hostEntry(linked, host.id)
      assert.deepStrictEqual([entry?.mode, entry?.status, entry?.version, linked[0]?.local], ["outbound", "connected", host.info.version, true])

      const relayed = yield* relayedClient(hub.port, hub.token, relayTicket(hub.board, host.id))
      assert.strictEqual((yield* relayed("host.info", undefined)).host_id, host.id)
      assert.isArray(yield* relayed("profiles.list", undefined))
      assert.isTrue(
        Exit.isFailure(
          yield* Effect.exit(
            relayed("link.hello", {
              host_id: host.id,
              name: "x",
              protocol: 1,
              version: "x",
              capabilities: [],
              commit: null,
              agents: false,
              updates_from: null,
            }),
          ),
        ),
      )

      const once = yield* hub.board("hub.hosts.openRelay", { host_id: host.id })
      const first = yield* relayedClient(hub.port, hub.token, Effect.succeed(once.ticket))
      assert.strictEqual((yield* first("host.info", undefined)).host_id, host.id)

      yield* hub.board("hub.hosts.update", { id: LinkId.make(added.id), name: "renamed", uplink: true })
      const renamed = hostEntry(yield* hub.board("hub.hosts.list", undefined), host.id)
      assert.deepStrictEqual([renamed?.name, renamed?.uplink], ["renamed", true])

      yield* hub.board("hub.hosts.remove", { id: LinkId.make(added.id) })
      assert.strictEqual((yield* hub.board("hub.hosts.list", undefined)).length, 1)
      assert.isTrue(Exit.isFailure(yield* Effect.exit(hub.board("hub.hosts.openRelay", { host_id: host.id }))))
    }),
  )

  itLive(
    "a host dials in with the hub token; a second one under its id is refused while it is connected",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const hub = yield* startBoard()
      const { host } = yield* dialIn(hub)
      assert.strictEqual(hostEntry(yield* hostsWhen(hub.board, isConnected(host.id)), host.id)?.mode, "inbound")

      const relayed = yield* relayedClient(hub.port, hub.token, relayTicket(hub.board, host.id))
      assert.strictEqual((yield* relayed("host.info", undefined)).host_id, host.id)
      assert.isArray(yield* relayed("profiles.list", undefined))

      const twin = yield* e2eDataDir
      yield* fs.writeFileString(`${twin}/host_id`, `${host.id}\n`)
      const { host: impostor } = yield* dialIn(hub, [], {}, twin)
      const refused = yield* impostor.log.pipe(
        Effect.repeat({ until: (log) => log.includes("is already connected to this hub"), schedule: Schedule.spaced("100 millis"), times: 100 }),
      )
      assert.include(refused, "is already connected to this hub")
      assert.strictEqual((yield* hub.board("hub.hosts.list", undefined)).filter((h) => h.id === host.id).length, 1)

      const stranger = yield* startBoard([...HOST_SERVE, "--hub", `http://127.0.0.1:${hub.port}`, "--hub-token", "wrong"])
      assert.isFalse((yield* hub.board("hub.hosts.list", undefined)).some((h) => h.id === stranger.id))
    }),
  )

  itLive(
    "a host the hub dials as a profile's assistant host can't be stood in for by one dialling in under its id",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const [hub, host] = [yield* startBoard(), yield* startBoard()]
      yield* linkHost(hub.board, host, host.id)
      const profile = yield* hub.board("profiles.create", { profile: { name: "Me" } })
      yield* hub.board("profiles.update", { id: profile.id, patch: { assistant_host: LinkId.make(host.id) } })

      yield* host.process.kill({ killSignal: "SIGKILL" })
      yield* hostsWhen(hub.board, (hs) => hostEntry(hs, host.id)?.connected === false)
      const twin = yield* e2eDataDir
      yield* fs.writeFileString(`${twin}/host_id`, `${host.id}\n`)
      const { host: impostor } = yield* dialIn(hub, [], {}, twin)
      const log = yield* impostor.log.pipe(
        Effect.repeat({ until: (said) => said.includes("isn't taken for it"), schedule: Schedule.spaced("100 millis"), times: 100 }),
      )
      assert.include(log, "links assistant host")
      assert.isFalse(hostEntry(yield* hub.board("hub.hosts.list", undefined), host.id)?.connected === true)
    }),
  )

  itLive(
    "a hub links a host over SSH: the forced command gives its token, and the hub follows it through a tunnel",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const host = yield* startBoard()
      const log = `${host.dataDir}/fake-ssh.log`
      const hub = yield* startBoard(HOST_SERVE, {
        HUNTAWAY_SSH_BIN: FAKE_SSH,
        FAKE_SSH_PORT: String(host.port),
        FAKE_SSH_DATA_DIR: host.dataDir,
        FAKE_SSH_LOG: log,
      })

      assert.isTrue(Exit.isFailure(yield* Effect.exit(hub.board("hub.hosts.addSsh", { target: "-oProxyCommand=evil" }))))
      assert.isFalse(yield* fs.exists(log), "ssh never ran for a target that starts with -")
      assert.include((yield* hub.board("hub.hosts.sshKey", undefined)).public_key, "ssh-ed25519")
      const added = yield* hub.board("hub.hosts.addSsh", { target: "me@there", ssh_port: 2222, remote_port: host.port })
      assert.strictEqual(added.id, host.id)
      const entry = hostEntry(yield* hostsWhen(hub.board, isConnected(host.id)), host.id)
      assert.deepStrictEqual([entry?.mode, entry?.url], ["ssh", "ssh://me@there"])

      const relayed = yield* relayedClient(hub.port, hub.token, relayTicket(hub.board, host.id))
      assert.strictEqual((yield* relayed("host.info", undefined)).host_id, host.id)

      const calls = (yield* fs.readFileString(log)).trim().split("\n")
      for (const part of ["IdentitiesOnly=yes", "BatchMode=yes", "StrictHostKeyChecking=accept-new", "UserKnownHostsFile=", '"-p","2222"', '"me@there","link"'])
        assert.include(calls[0] ?? "", part)
      assert.isTrue(calls.some((call) => call.includes("ExitOnForwardFailure=yes") && call.includes(`:127.0.0.1:${host.port}`)))
    }),
  )

  itLive(
    "ssh-host says at once that no host runs when one is being added, and otherwise waits for one that comes back",
    Effect.gen(function* () {
      const [path, spawner, dataDir, port] = [yield* Path.Path, yield* ChildProcessSpawner.ChildProcessSpawner, yield* e2eDataDir, yield* freePort]
      const bin = yield* path.fromFileUrl(launcherUrl)
      const sshHost = (original: string) =>
        spawner.spawn(
          ChildProcess.make(bin, ["ssh-host", "--port", String(port), "--data-dir", dataDir], { env: { SSH_ORIGINAL_COMMAND: original }, extendEnv: true }),
        )

      const [, refused, code] = yield* output(yield* sshHost("link"))
      assert.notStrictEqual(Number(code), 0)
      assert.include(refused, "no host is running on port")

      const waiting = yield* sshHost("ensure")
      const host = yield* startServer([...HOST_SERVE, "--port", String(port)], {}, dataDir)
      const [printed, , ok] = yield* output(waiting)
      assert.strictEqual(Number(ok), 0)
      const line = yield* Schema.decodeEffect(SshHostLine)(printed.trim())
      assert.deepStrictEqual([line.token, line.started, line.port], [host.token, false, port])
      assert.isString(line.info.host_id)
    }),
  )

  itLive(
    "a hub pushes its code to a linked host, which says it is up to date or refuses another branch",
    Effect.gen(function* () {
      const [fs, repos] = [yield* FileSystem.FileSystem, yield* e2eDataDir]
      yield* git(repos, ["init", "-q", "-b", "main", "hub"])
      yield* fs.makeDirectory(`${repos}/hub/apps/web`, { recursive: true })
      yield* fs.writeFileString(`${repos}/hub/Cargo.toml`, "")
      yield* fs.writeFileString(`${repos}/hub/apps/web/package.json`, "{}")
      yield* git(`${repos}/hub`, ["add", "-A"])
      yield* git(`${repos}/hub`, ["commit", "-q", "-m", "one"])
      for (const name of ["host", "other", "ahead", "third"]) yield* git(repos, ["clone", "-q", "hub", name])
      yield* git(`${repos}/other`, ["checkout", "-q", "-b", "elsewhere"])
      yield* fs.writeFileString(`${repos}/ahead/more.txt`, "more")
      yield* git(`${repos}/ahead`, ["add", "-A"])
      yield* git(`${repos}/ahead`, ["commit", "-q", "-m", "two"])
      yield* git(`${repos}/third`, ["checkout", "-q", "-b", "elsewhere"])

      const hub = yield* startBoard([...HOST_SERVE, "--source-dir", `${repos}/hub`])
      const linkSource = (dir: string) =>
        Effect.gen(function* () {
          const h = yield* startBoard([...HOST_SERVE, "--source-dir", dir])
          yield* linkHost(hub.board, h, h.id)
          return LinkId.make(h.id)
        })

      assert.deepStrictEqual(yield* hub.board("hub.hosts.pushUpdate", { id: yield* linkSource(`${repos}/host`) }), { ok: true, up_to_date: true })
      assert.deepStrictEqual(yield* hub.board("hub.hosts.pushUpdate", { id: yield* linkSource(`${repos}/ahead`) }), { ok: true, up_to_date: true })

      const other = yield* linkSource(`${repos}/other`)
      const refused = yield* Effect.flip(hub.board("hub.hosts.pushUpdate", { id: other }))
      assert.strictEqual(refused._tag, "Unavailable")
      assert.include(refused._tag === "Unavailable" ? refused.reason : "", "is on elsewhere, the hub's on main")

      const third = yield* linkSource(`${repos}/third`)
      const atOnce = yield* Effect.forEach(
        Array.from({ length: 24 }, (_, i) => (i % 2 === 0 ? other : third)),
        (id) => Effect.flip(hub.board("hub.hosts.pushUpdate", { id })),
        { concurrency: "unbounded" },
      )
      for (const e of atOnce) assert.include(e._tag === "Unavailable" ? e.reason : e._tag, "is on elsewhere, the hub's on main")
      assert.strictEqual((yield* Effect.flip(hub.board("hub.hosts.pushUpdate", { id: LinkId.make(hub.id) })))._tag, "Invalid")
    }),
  )

  it.live.skipIf(systemChrome === null)(
    "a task's browser on a host that dialled in is reached through the hub's relay, at the size its ticket was given (HE-93)",
    () =>
      live(
        Effect.gen(function* () {
          const hub = yield* startBoard()
          const { host } = yield* dialIn(hub, [], { HUNTAWAY_CHROME: systemChrome ?? "", HUNTAWAY_CHROME_SANDBOX: "0" })
          yield* hostsWhen(hub.board, isConnected(host.id))
          const relayed = yield* relayedClient(hub.port, hub.token, relayTicket(hub.board, host.id))
          const profile = yield* relayed("profiles.create", { profile: { name: "Me" } })
          const task = yield* relayed("tasks.create", { task: { profile_id: profile.id, title: "Look" } })

          const { ticket } = yield* relayed("browser.open", { task_id: task.id, width: 640, height: 480 })
          const relay = yield* hub.board("hub.hosts.openRelay", { host_id: host.id, path: `/api/browser/${ticket}` })
          const ws = yield* Effect.acquireRelease(
            Effect.sync(() => new NodeWS.WebSocket(`ws://127.0.0.1:${hub.port}/api/relay/${relay.ticket}`)),
            (made) => Effect.sync(() => made.terminate()),
          )
          const viewport = yield* Effect.callback<BrowserServerFrame, string>((resume) => {
            ws.on("message", (data, binary) => {
              if (binary || !Buffer.isBuffer(data)) return
              const frame = decodeFrame(data.toString("utf8"))
              if (Option.isSome(frame) && frame.value.type === "viewport") resume(Effect.succeed(frame.value))
            })
            ws.once("close", (code) => resume(Effect.fail(`the browser's socket closed (${code})`)))
          }).pipe(Effect.timeoutOrElse({ duration: "30 seconds", orElse: () => Effect.fail("no viewport from the host's browser") }))
          assert.deepStrictEqual(viewport, { type: "viewport", width: 640, height: 480 })
        }),
      ),
  )
})
