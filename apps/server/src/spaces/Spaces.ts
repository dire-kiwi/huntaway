import { Clock, Context, DateTime, Effect, Fiber, FiberMap, FileSystem, Layer, Option, Redacted, Ref, Schedule } from "effect"
import { SecureRandom } from "effect/crypto"
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http"
import { Invalid, NotFound, Timestamp, Unavailable } from "@huntaway/contracts"
import type { AgentConfigId, NewSpace, Space, SpacesStatus, SpaceView } from "@huntaway/contracts"
import { apiEnv, configDir } from "../agents/configEnv.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { CLAUDE_STATE, claudeFiles, codexFiles } from "./agentFiles.ts"
import type { HomeFile } from "./agentFiles.ts"
import { cname, DESKTOP_USER, dockerfile, imageTag, isSpaceId, NAME_PREFIX, nameProblem, portOf, runArgs, tokenOf, toSpace } from "./containers.ts"
import type { Inspected } from "./containers.ts"
import { Docker } from "./Docker.ts"
import type { DockerError } from "./Docker.ts"
import * as sd from "./spacesd.ts"

const VIEW_SECONDS = 3600
const HEALTHY_TRIES = 120
export const TOOLS_SETTING = "spaces_tools"
export const BASH_MAX_SECONDS = 600
export type RelayTarget = { readonly id: string; readonly port: number }

const unavailable = (reason: string) => new Unavailable({ what: "spaces", reason })
const mapDocker = <A>(fx: Effect.Effect<A, DockerError>) => Effect.mapError(fx, (e) => unavailable(e.reason))
const spaceOf = (c: Inspected, detail: string | null) => {
  const s = toSpace(c, detail)
  return s === null ? Effect.die(`not a Space: ${c.Name}`) : Effect.succeed(s)
}
const changed = (space: Space, patch: Partial<Space>): Space => Object.assign({}, space, patch)

export class Spaces extends Context.Service<Spaces>()("huntaway-server/spaces/Spaces", {
  make: Effect.gen(function* () {
    const docker = yield* Docker
    const config = yield* ServerConfig
    const hostId = (yield* Identity).hostId
    const configs = yield* AgentConfigRepo
    const settings = yield* SettingsRepo
    const fs = yield* FileSystem.FileSystem
    const http = yield* HttpClient.HttpClient
    const random = yield* SecureRandom.SecureRandom
    const base = config.spacesImage
    const image = imageTag(base)
    const pending = yield* Ref.make<ReadonlyMap<string, Space>>(new Map())
    const work = yield* FiberMap.make<string>()
    const relays = yield* Ref.make<ReadonlyMap<string, RelayTarget & { readonly expires: number }>>(new Map())
    const sessions = yield* Ref.make<ReadonlyMap<string, string>>(new Map())

    const hex = (bytes: number) => Effect.map(random.randomBytes(bytes), (b) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join(""))
    const setPending = (space: Space | null, id: string) =>
      Ref.update(pending, (m) => {
        const next = new Map(m)
        if (space === null) next.delete(id)
        else next.set(id, space)
        return next
      })
    const container = Effect.fnUntraced(function* (id: string) {
      if (!isSpaceId(id)) return yield* new NotFound({ what: "space", id })
      return (yield* mapDocker(docker.inspect(`${NAME_PREFIX}${id}`))) ?? (yield* new NotFound({ what: "space", id }))
    })
    const running = Effect.fnUntraced(function* (id: string) {
      const c = yield* container(id)
      if (c.State.Status !== "running") return yield* unavailable("The Space isn't running.")
      return c
    })
    const epOf = Effect.fnUntraced(function* (c: Inspected) {
      const port = portOf(c)
      const token = tokenOf(c)
      if (port === null || token === null) return yield* unavailable("The Space's spacesd isn't reachable.")
      return { port, token }
    })
    const list = Effect.gen(function* () {
      const fromDocker = (yield* docker.list(hostId).pipe(Effect.orElseSucceed(() => []))).flatMap((l) => {
        const s = toSpace(l.container, l.status)
        return s === null ? [] : [s]
      })
      const held = yield* Ref.get(pending)
      const ids = new Set(fromDocker.map((s) => s.id))
      return [...fromDocker.map((s) => held.get(s.id) ?? s), ...[...held.values()].filter((s) => !ids.has(s.id))].toSorted((a, b) =>
        a.created_at.localeCompare(b.created_at),
      )
    })
    const agentTools = Effect.map(settings.get(TOOLS_SETTING), (v) => v === "true")
    const status = Effect.gen(function* () {
      const v = yield* docker.version
      return {
        docker: "reason" in v ? { available: false, version: null, reason: v.reason } : { available: true, version: v.version, reason: null },
        agent_tools: yield* agentTools,
        base_image: base,
        spaces: "reason" in v ? [] : yield* list,
      } satisfies SpacesStatus
    }).pipe(Effect.withSpan("Spaces.status"))

    const configFor = Effect.fnUntraced(function* (id: AgentConfigId | null | undefined, agent: "claude" | "codex", field: string) {
      if (id === null || id === undefined) return null
      const cfg = Option.getOrNull(yield* configs.get(id))
      if (cfg === null) return yield* new NotFound({ what: "agent config", id })
      if (cfg.agent !== agent)
        return yield* new Invalid({
          field,
          reason: `${cfg.name} is ${cfg.agent === "codex" ? "a Codex" : cfg.agent === "acp" ? "an ACP agent's" : "a Claude Code"} config`,
        })
      return cfg
    })
    const readText = (path: string) => fs.readFileString(path).pipe(Effect.orElseSucceed(() => null))
    const writeHome = Effect.fnUntraced(function* (name: string, files: ReadonlyArray<HomeFile>, onlyNew = false) {
      for (const f of files) {
        const script = `set -e; h=$(getent passwd "$(id -un)" | cut -d: -f6); f="\${h:-$HOME}/$1"; ${onlyNew ? '[ -e "$f" ] && exit 0; ' : ""}mkdir -p "$(dirname "$f")"; ${f.secret ? "umask 077; " : ""}cat > "$f.tmp"; mv "$f.tmp" "$f"`
        const r = yield* mapDocker(docker.exec(name, DESKTOP_USER, ["sh", "-c", script, "sh", f.path], { stdin: f.contents }))
        if (r.code !== 0) return yield* unavailable(`couldn't write ~/${f.path} in the Space: ${r.stderr.trim().slice(0, 200)}`)
      }
      return yield* Effect.void
    })
    const copyAgents = Effect.fnUntraced(function* (space: Space) {
      const files: Array<HomeFile> = []
      const claude = space.claude_config_id === null ? null : Option.getOrNull(yield* configs.get(space.claude_config_id))
      if (claude !== null) {
        const dir = configDir(claude, config.home)
        const key = claude.api_url === null ? null : (yield* configs.keys(claude.id)).api_key
        const proxyEnv = apiEnv(claude, key === null ? null : Redacted.value(key)).map(
          ([k, v]) => [k, k === "ANTHROPIC_BASE_URL" ? v.replace(/\/\/(127\.0\.0\.1|localhost)(?=[:/]|$)/u, "//host.docker.internal") : v] as const,
        )
        files.push(
          ...claudeFiles({
            credentials: yield* readText(`${dir}/.credentials.json`),
            settings: yield* readText(`${dir}/settings.json`),
            memory: yield* readText(`${dir}/CLAUDE.md`),
            proxyEnv,
          }),
        )
      }
      const codex = space.codex_config_id === null ? null : Option.getOrNull(yield* configs.get(space.codex_config_id))
      if (codex !== null) {
        const dir = configDir(codex, config.home)
        files.push(...codexFiles({ auth: yield* readText(`${dir}/auth.json`), config: yield* readText(`${dir}/config.toml`) }))
      }
      const name = `${NAME_PREFIX}${space.id}`
      yield* writeHome(name, files)
      if (space.claude_config_id !== null) yield* writeHome(name, [{ path: ".claude.json", contents: CLAUDE_STATE, secret: false }], true)
    })
    const healthy = (id: string) =>
      Effect.gen(function* () {
        const c = yield* container(id)
        if (c.State.Status !== "running") return yield* unavailable(`the container is ${c.State.Status}`)
        const port = portOf(c)
        if (port === null) return yield* unavailable("spacesd's port isn't published")
        const r = yield* http.execute(HttpClientRequest.get(`http://127.0.0.1:${port}/health`)).pipe(
          Effect.mapError(() => unavailable("spacesd isn't answering")),
          Effect.provideService(FetchHttpClient.RequestInit, sd.NO_REDIRECTS),
        )
        if (r.status !== 204 && r.status !== 200) return yield* unavailable(`spacesd answered its health check with ${r.status}`)
        return port
      }).pipe(Effect.retry({ schedule: Schedule.spaced("1 second"), times: HEALTHY_TRIES }))

    const inBackground = (space: Space, body: (step: (detail: string) => Effect.Effect<void>) => Effect.Effect<void, NotFound | Unavailable>) =>
      Effect.gen(function* () {
        const step = (detail: string) => setPending(changed(space, { state: "preparing", detail }), space.id)
        yield* step("Starting")
        yield* FiberMap.run(
          work,
          space.id,
          body(step).pipe(
            Effect.andThen(setPending(null, space.id)),
            Effect.catch((e) =>
              Effect.andThen(
                Effect.logWarning(`space ${space.id}: ${e._tag === "NotFound" ? "its container went" : e.reason}`),
                setPending(changed(space, { state: "failed", detail: e._tag === "NotFound" ? "Its container went." : e.reason }), space.id),
              ),
            ),
            Effect.annotateLogs({ module: "spaces" }),
          ),
        )
      })
    const post = (port: number, token: string, body: string, session: string | null) =>
      http
        .execute(
          HttpClientRequest.post(`http://127.0.0.1:${port}${sd.MCP_PATH}`).pipe(
            HttpClientRequest.setHeaders({
              authorization: `Bearer ${token}`,
              accept: "application/json, text/event-stream",
              "mcp-protocol-version": sd.MCP_PROTOCOL,
              ...(session === null ? {} : { "mcp-session-id": session }),
            }),
            HttpClientRequest.bodyText(body, "application/json"),
          ),
        )
        .pipe(
          Effect.provideService(FetchHttpClient.RequestInit, sd.NO_REDIRECTS),
          Effect.flatMap((r) =>
            Effect.map(r.text, (text) => ({ status: r.status, session: r.headers["mcp-session-id"] ?? null, type: r.headers["content-type"] ?? "", text })),
          ),
          Effect.timeout("3 minutes"),
          Effect.mapError(() => unavailable("spacesd isn't answering")),
        )
    const openSession = Effect.fnUntraced(function* (port: number, token: string) {
      const init = yield* post(port, token, sd.requestBody(1, "initialize", sd.INITIALIZE), null)
      if (init.status === 401) return yield* unavailable("spacesd refused the Space's token")
      if (init.status !== 200) return yield* unavailable(`spacesd answered ${init.status}`)
      if (init.session !== null) yield* post(port, token, sd.notification("notifications/initialized"), init.session)
      return init.session
    })

    return {
      status,
      create: Effect.fn("Spaces.create")(function* (input: NewSpace) {
        const problem = nameProblem(input.name)
        if (problem !== null) return yield* new Invalid({ field: "name", reason: problem })
        const claude = yield* configFor(input.claude_config_id, "claude", "claude_config_id")
        const codex = yield* configFor(input.codex_config_id, "codex", "codex_config_id")
        const v = yield* docker.version
        if ("reason" in v) return yield* unavailable(`Docker isn't available: ${v.reason}`)
        const id = (yield* hex(5)).toLowerCase()
        const space: Space = {
          id,
          name: input.name.trim(),
          image,
          state: "preparing",
          detail: "Starting",
          direct: input.direct === true,
          claude_config_id: claude?.id ?? null,
          codex_config_id: codex?.id ?? null,
          created_at: yield* nowTimestamp,
        }
        const token = yield* hex(24)
        yield* inBackground(space, (step) =>
          Effect.gen(function* () {
            if (!(yield* docker.imageExists(image))) {
              if (!(yield* docker.imageExists(base))) {
                yield* step(`Pulling ${base}`)
                yield* docker.pull(base)
              }
              yield* step("Building Huntaway's image (Claude Code and Codex)")
              yield* docker.build(image, dockerfile(base))
            }
            yield* step("Starting the container")
            yield* docker.run(
              runArgs({
                id,
                name: space.name,
                image,
                hostId,
                token,
                direct: space.direct,
                claude: space.claude_config_id,
                codex: space.codex_config_id,
                createdAt: space.created_at,
              }),
            )
            yield* step("Waiting for its desktop")
            yield* healthy(id)
            yield* step("Copying sign-ins")
            yield* copyAgents(space)
          }).pipe(Effect.mapError((e) => (e._tag === "DockerError" ? unavailable(e.reason) : e))),
        )
        return space
      }),
      start: Effect.fn("Spaces.start")(function* (id: string) {
        const c = yield* container(id)
        const space = yield* spaceOf(c, null)
        const held = (yield* Ref.get(pending)).get(id)
        if (c.State.Status === "running" && held?.state !== "failed") return held ?? space
        if (c.State.Status !== "running") yield* mapDocker(docker.start(cname(c)))
        yield* inBackground(space, (step) =>
          Effect.andThen(step("Waiting for its desktop"), Effect.andThen(healthy(id), Effect.andThen(step("Copying sign-ins"), copyAgents(space)))),
        )
        return changed(space, { state: "preparing", detail: "Starting" })
      }),
      stop: Effect.fn("Spaces.stop")(function* (id: string) {
        const c = yield* container(id)
        yield* FiberMap.remove(work, id)
        yield* setPending(null, id)
        yield* mapDocker(docker.stop(cname(c)))
        return yield* spaceOf(yield* container(id), null)
      }),
      remove: Effect.fn("Spaces.remove")(function* (id: string) {
        if (!isSpaceId(id)) return yield* new NotFound({ what: "space", id })
        const held = (yield* Ref.get(pending)).has(id)
        yield* FiberMap.remove(work, id)
        yield* setPending(null, id)
        yield* Ref.update(relays, (m) => new Map([...m].filter(([, r]) => r.id !== id)))
        yield* Ref.update(sessions, (m) => new Map([...m].filter(([k]) => !k.startsWith(`${id}/`))))
        const c = yield* mapDocker(docker.inspect(`${NAME_PREFIX}${id}`))
        if (c === null) return held ? yield* Effect.void : yield* new NotFound({ what: "space", id })
        return yield* mapDocker(docker.remove(cname(c)))
      }),
      syncAgents: Effect.fn("Spaces.syncAgents")(function* (id: string) {
        const space = yield* spaceOf(yield* running(id), null)
        yield* copyAgents(space)
        if ((yield* Ref.get(pending)).get(id)?.state === "failed") yield* setPending(null, id)
        return space
      }),
      view: Effect.fn("Spaces.view")(function* (id: string, interactive: boolean) {
        const c = yield* running(id)
        const { port, token } = yield* epOf(c)
        const req = sd.viewerTicketRequest({
          ttlSeconds: VIEW_SECONDS,
          policy: interactive ? sd.POLICY_ALLOW_ACTIVATION : sd.POLICY_VIEW_ONLY,
          clipboard: interactive,
          filesRoot: interactive ? "~" : "",
        })
        const answer = yield* sd.postGrpc(http, port, token, sd.CREATE_VIEWER_TICKET, req).pipe(
          Effect.map((r) => sd.headerStatus(r.headers) ?? (r.status === 200 ? sd.parseViewerTicket(r.body) : `spacesd answered ${r.status}`)),
          Effect.mapError(() => unavailable("spacesd isn't answering")),
        )
        if (typeof answer === "string") return yield* unavailable(answer)
        const relay = yield* hex(24)
        const now = yield* Clock.currentTimeMillis
        const expires = now + VIEW_SECONDS * 1000
        yield* Ref.update(relays, (m) => new Map([...[...m].filter(([, r]) => r.expires > now), [relay, { id, port, expires }]]))
        return {
          relay_path: `/api/spaces/v/${relay}/viewer/`,
          direct_port: (yield* spaceOf(c, null)).direct ? port : null,
          fragment: `#ticket=${encodeURIComponent(answer.ticket)}`,
          expires_at: Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(expires))),
        } satisfies SpaceView
      }),
      settled: Effect.fn("Spaces.settled")(function* (id: string) {
        const fiber = yield* FiberMap.get(work, id)
        if (Option.isSome(fiber)) yield* Fiber.await(fiber.value)
        return (yield* Ref.get(pending)).get(id) ?? (yield* spaceOf(yield* container(id), null))
      }),
      relayTarget: (ticket: string) =>
        Effect.gen(function* () {
          const r = (yield* Ref.get(relays)).get(ticket)
          return r === undefined || r.expires <= (yield* Clock.currentTimeMillis) ? null : { id: r.id, port: r.port }
        }),
      setAgentTools: Effect.fn("Spaces.setAgentTools")(function* (on: boolean) {
        yield* settings.set(TOOLS_SETTING, on ? "true" : null)
        return yield* status
      }),
      toolsEnabled: agentTools,
      toolsAvailable: Effect.flatMap(agentTools, (on) => (on ? Effect.map(docker.version, (v) => !("reason" in v)) : Effect.succeed(false))),
      find: Effect.fn("Spaces.find")(function* (ref: string) {
        const r = ref.trim()
        const all = yield* list
        const byId = all.find((s) => s.id === r.toLowerCase())
        if (byId !== undefined) return byId
        const exact = all.filter((s) => s.name === r)
        const matched = exact.length > 0 ? exact : all.filter((s) => s.name.toLowerCase() === r.toLowerCase())
        if (matched.length > 1)
          return yield* new Invalid({
            field: "space",
            reason: `${matched.length} Spaces are named ${r}: name one by its id (${matched.map((s) => s.id).join(", ")})`,
          })
        return matched[0] ?? (yield* new NotFound({ what: "space", id: r }))
      }),
      bash: Effect.fn("Spaces.bash")(function* (id: string, command: string, seconds: number) {
        const c = yield* running(id)
        const limit = Math.max(1, Math.min(BASH_MAX_SECONDS, Math.round(seconds)))
        const script = 'h=$(getent passwd "$(id -un)" | cut -d: -f6); export HOME="${h:-$HOME}"; cd "$HOME" 2>/dev/null; exec bash -lc "$1"'
        return yield* mapDocker(
          docker.exec(cname(c), DESKTOP_USER, ["timeout", "--kill-after=5", `${limit}`, "sh", "-c", script, "sh", command], {
            timeout: `${limit + 30} seconds`,
          }),
        )
      }),
      driver: Effect.fn("Spaces.driver")(function* (id: string, key: string, method: string, params: unknown) {
        const { port, token } = yield* epOf(yield* running(id))
        const at = `${id}/${key}`
        const body = sd.requestBody(2, method, params)
        const known = (yield* Ref.get(sessions)).get(at)
        let session = known ?? (yield* openSession(port, token))
        let r = yield* post(port, token, body, session)
        if (known !== undefined && (r.status === 404 || r.status === 400)) {
          session = yield* openSession(port, token)
          r = yield* post(port, token, body, session)
        }
        yield* Ref.update(sessions, (m) => (session === null ? m : new Map(m).set(at, session)))
        if (r.status === 401) return { error: "spacesd refused the Space's token" }
        return r.status !== 200 ? { error: `spacesd answered ${r.status}` } : sd.parseAnswer(r.type, r.text, 2)
      }),
      endpoint: Effect.fn("Spaces.endpoint")(function* (id: string) {
        return yield* epOf(yield* running(id))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
