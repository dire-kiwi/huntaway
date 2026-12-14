import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { HttpClient, HttpClientResponse } from "effect/http"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { TestPlatform, tempDir } from "@huntaway/testing"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { LABEL, NAME_PREFIX } from "./containers.ts"
import type { Inspected } from "./containers.ts"
import { Docker, DockerError } from "./Docker.ts"
import { Spaces } from "./Spaces.ts"

const fake = {
  images: new Set<string>(),
  containers: new Map<string, Inspected>(),
  files: new Map<string, Map<string, string>>(),
  calls: [] as Array<string>,
  runFails: null as string | null,
}
const flag = (args: ReadonlyArray<string>, name: string) => args.flatMap((a, i) => (a === name ? [args[i + 1] ?? ""] : []))

const FakeDockerLive = Layer.succeed(
  Docker,
  Docker.of({
    version: Effect.succeed({ version: "29.0.0" }),
    list: (hostId) =>
      Effect.succeed(
        [...fake.containers.values()]
          .filter((c) => c.Config.Labels?.[LABEL.host] === hostId)
          .map((container) => ({ container, status: container.State.Status === "running" ? "Up 1 second" : "Exited (0)" })),
      ),
    inspect: (name) => Effect.succeed(fake.containers.get(name) ?? null),
    imageExists: (ref) => Effect.succeed(fake.images.has(ref)),
    pull: (ref) => Effect.sync(() => (fake.calls.push(`pull ${ref}`), fake.images.add(ref))),
    build: (tag) => Effect.sync(() => (fake.calls.push(`build ${tag}`), fake.images.add(tag))),
    run: (args) =>
      Effect.gen(function* () {
        if (fake.runFails !== null) return yield* new DockerError({ reason: fake.runFails })
        const name = flag(args, "--name")[0] ?? ""
        const labels = Object.fromEntries(flag(args, "--label").map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)]))
        fake.containers.set(name, {
          Name: `/${name}`,
          State: { Status: "running" },
          Config: { Image: args.at(-1) ?? "", Env: flag(args, "--env"), Labels: labels },
          NetworkSettings: { Ports: { "3211/tcp": [{ HostIp: "127.0.0.1", HostPort: "40001" }] } },
        })
        return name
      }),
    start: (name) => Effect.sync(() => fake.calls.push(`start ${name}`)),
    stop: (name) =>
      Effect.sync(() => {
        const c = fake.containers.get(name)
        if (c !== undefined) fake.containers.set(name, { ...c, State: { Status: "exited" } })
      }),
    remove: (name) => Effect.sync(() => fake.containers.delete(name)),
    exec: (name, _user, argv, options = {}) =>
      Effect.sync(() => {
        const files = fake.files.get(name) ?? new Map<string, string>()
        files.set(argv.at(-1) ?? "", options.stdin ?? "")
        fake.files.set(name, files)
        return { code: 0, stdout: "", stderr: "" }
      }),
  }),
)

const fakeSpacesd = HttpClient.make((request, url) =>
  Effect.sync(() => {
    if (url.pathname === "/health") return HttpClientResponse.fromWeb(request, new Response(null, { status: 204 }))
    const ticket = [...new TextEncoder().encode("v1.tick")]
    const msg = [0x0a, ticket.length, ...ticket]
    return HttpClientResponse.fromWeb(request, new Response(Uint8Array.from([0, 0, 0, 0, msg.length, ...msg]), { status: 200 }))
  }),
)

const TestSpaces = Spaces.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(FakeDockerLive, AgentConfigRepo.layer, SettingsRepo.layer, Layer.succeed(HttpClient.HttpClient, fakeSpacesd))),
  Layer.provideMerge(TestPlatform()),
)
type SpacesEnv = Layer.Success<typeof TestSpaces> | Scope.Scope
const test = <A, E>(name: string, eff: Effect.Effect<A, E, SpacesEnv>) => it.effect(name, () => eff.pipe(Effect.provide(TestSpaces)))

let configs = 0
const claudeConfig = Effect.gen(function* () {
  const dir = yield* tempDir
  yield* (yield* FileSystem.FileSystem)
    .writeFileString(`${dir}/.credentials.json`, '{"claudeAiOauth":{"accessToken":"at","refreshToken":"rt"}}')
    .pipe(Effect.orDie)
  const id = AgentConfigId.make(`cfg-${++configs}`)
  yield* (yield* AgentConfigRepo).insert(id, Timestamp.make("2026-11-15T00:00:00.000Z"), { name: "work", config_dir: dir, agent: "claude" })
  return id
})

describe("Spaces", () => {
  test(
    "builds once, runs with scrubbed credentials, issues relay tickets until deleted, and reports validation/run failures",
    Effect.gen(function* () {
      const [spaces, config] = [yield* Spaces, yield* claudeConfig]
      const made = yield* spaces.create({ name: " Tests ", claude_config_id: config })
      assert.deepStrictEqual([made.state, made.name, (yield* spaces.settled(made.id)).state], ["preparing", "Tests", "running"])
      assert.deepStrictEqual(fake.calls.slice(0, 2), ["pull ghcr.io/trycua/linux:24.04", `build ${made.image}`])

      const listed = (yield* spaces.status).spaces.find((s) => s.id === made.id)
      assert.deepStrictEqual([listed?.state, listed?.claude_config_id], ["running", config])
      const creds = fake.files.get(`${NAME_PREFIX}${made.id}`)?.get(".claude/.credentials.json") ?? ""
      assert.isTrue(creds.includes('"accessToken": "at"') && !creds.includes("rt"))

      const two = yield* spaces.create({ name: "Two", claude_config_id: config })
      yield* spaces.settled(two.id)
      assert.strictEqual(fake.calls.filter((c) => c.startsWith("pull") || c.startsWith("build")).length, 2)

      const view = yield* spaces.view(two.id, true)
      assert.deepStrictEqual([view.fragment, view.direct_port], ["#ticket=v1.tick", null])
      const ticket = view.relay_path.split("/")[4] ?? ""
      assert.deepStrictEqual([yield* spaces.relayTarget(ticket), yield* spaces.relayTarget("nope")], [{ id: two.id, port: 40001 }, null])
      yield* spaces.remove(two.id)
      assert.deepStrictEqual([yield* spaces.relayTarget(ticket), (yield* Effect.flip(spaces.view(two.id, true)))._tag], [null, "NotFound"])

      assert.strictEqual((yield* Effect.flip(spaces.create({ name: " " })))._tag, "Invalid")
      const wrong = yield* Effect.flip(spaces.create({ name: "x", codex_config_id: config }))
      assert.strictEqual(wrong._tag === "Invalid" ? wrong.field : null, "codex_config_id")
      assert.strictEqual((yield* Effect.flip(spaces.create({ name: "x", claude_config_id: AgentConfigId.make("gone") })))._tag, "NotFound")

      fake.runFails = "docker run: no space left on device"
      const doomed = yield* spaces.create({ name: "Doomed" })
      const failed = yield* spaces.settled(doomed.id)
      fake.runFails = null
      assert.deepStrictEqual([failed.state, failed.detail], ["failed", "docker run: no space left on device"])
      yield* spaces.remove(doomed.id)
      assert.isUndefined((yield* spaces.status).spaces.find((x) => x.id === doomed.id))
    }),
  )
})
