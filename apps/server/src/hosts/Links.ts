import { Context, Effect, Layer, Option, Redacted, Stream } from "effect"
import { HttpClient } from "effect/http"
import { RpcClient } from "effect/rpc"
import { HostId, HostRpcGroup, Invalid, LinkId, LinkRefused, NotFound, RpcNdjson } from "@huntaway/contracts"
import type { Host, HostInfo, LinkHello } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { About } from "../settings/About.ts"
import { authHeader, dials, helloOf, LinkConnections } from "./LinkConnections.ts"
import type { LinkView } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"
import type { LinkRow } from "./LinkRepo.ts"
import { Mesh, sameHosts } from "./Mesh.ts"
import { checkTarget, Ssh } from "./Ssh.ts"

const validPort = (port: number) => Number.isInteger(port) && port > 0 && port <= 65535

export const localEntry = (info: HostInfo): Host => ({
  id: info.host_id,
  name: info.host_name,
  local: true,
  connected: true,
  mode: "local",
  agents: info.agents,
  url: null,
  version: info.version,
  protocol: info.protocol,
  capabilities: info.capabilities,
  commit: info.commit,
  updates_from: info.updates_from,
  last_seen: null,
  last_message_at: null,
  uplink: false,
  ...(info.role === undefined ? {} : { role: info.role }),
})

export const linkEntry = (row: LinkRow, view: LinkView | undefined): Host => {
  const hello = view?.hello ?? null
  const live = view?.status === "connected" || view?.status === "needs_update"
  return {
    id: HostId.make(row.id),
    name: row.name,
    local: false,
    connected: view?.status === "connected",
    mode: live && view?.via === "dial-in" ? "inbound" : live && view?.via === "reverse" ? "reverse" : row.mode,
    agents: live ? (hello?.agents ?? null) : null,
    url: row.ssh === null ? row.url : `ssh://${row.ssh.target}`,
    version: live ? (hello?.version ?? null) : null,
    protocol: live ? (hello?.protocol ?? null) : null,
    capabilities: live ? (hello?.capabilities ?? []) : [],
    commit: live ? (hello?.commit ?? null) : null,
    updates_from: live ? (hello?.updates_from ?? null) : null,
    last_seen: row.last_seen,
    last_message_at: live ? (view?.last_message_at ?? null) : null,
    uplink: row.uplink,
    ...(row.mode === "outbound" || row.mode === "ssh" || row.mode === "inbound" ? { mesh: row.mesh } : {}),
    ...(live && hello?.role !== undefined ? { role: hello.role } : {}),
    status: view?.status ?? (dials(row) ? "connecting" : "offline"),
    status_reason: view?.reason ?? null,
  }
}

type Change = { readonly name?: string | undefined; readonly uplink?: boolean | undefined; readonly mesh?: boolean | undefined }

export class Links extends Context.Service<Links>()("huntaway-server/hosts/Links", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* LinkRepo
    const connections = yield* LinkConnections
    const about = yield* About
    const identity = yield* Identity
    const configs = yield* AgentConfigs
    const http = yield* HttpClient.HttpClient
    const ssh = yield* Ssh
    const mesh = yield* Mesh

    const list = Effect.gen(function* () {
      const views = yield* connections.views
      return [localEntry(yield* about.info), ...(yield* repo.list).map((row) => linkEntry(row, views.get(row.id))), ...(yield* mesh.entries)]
    })

    const probe = (url: string, token: string) =>
      Effect.gen(function* () {
        const ctx = yield* Layer.build(Layer.mergeAll(RpcClient.layerProtocolHttp({ url: `${url}/api/rpc` }).pipe(Layer.provide(RpcNdjson)), authHeader(token)))
        return yield* (yield* RpcClient.make(HostRpcGroup, { flatten: true }).pipe(Effect.provideContext(ctx)))("host.info", undefined)
      }).pipe(
        Effect.scoped,
        Effect.provideService(HttpClient.HttpClient, http),
        Effect.timeoutOption("10 seconds"),
        Effect.mapError((e) =>
          e._tag === "Unauthorized" || e._tag === "Forbidden"
            ? new Invalid({ field: "token", reason: `${url} refused the token` })
            : new Invalid({ field: "url", reason: `can't reach ${url}: ${e.message}` }),
        ),
        Effect.flatMap(
          Option.match({ onNone: () => Effect.fail(new Invalid({ field: "url", reason: `${url} didn't answer in time` })), onSome: Effect.succeed }),
        ),
      )

    const startSaved = (id: LinkId) =>
      Effect.gen(function* () {
        const row = yield* repo.get(id)
        if (row !== null) yield* connections.start(row)
        yield* connections.touch
        return row
      })

    return {
      list,
      watch: Stream.concat(
        Stream.fromEffect(list),
        Stream.mapEffect(Stream.merge(connections.changes, mesh.changes), () => list, { concurrency: 1 }),
      ).pipe(Stream.changesWith(sameHosts)),
      add: Effect.fn("Links.add")(function* (given: string, tokenGiven: string) {
        const [url, token] = [given.trim().replace(/\/+$/, ""), tokenGiven.trim()]
        if (!/^https?:\/\/[^/\s]+/.test(url)) return yield* new Invalid({ field: "url", reason: "enter the host's URL, as http(s)://host:port" })
        if (!token) return yield* new Invalid({ field: "token", reason: "enter the host's board token" })
        const info = yield* probe(url, token)
        if (info.host_id === identity.hostId) return yield* new Invalid({ field: "url", reason: "that's this host" })
        const id = LinkId.make(info.host_id)
        const now = yield* nowTimestamp
        yield* repo.upsert({ id, name: info.host_name, mode: "outbound", url, token, ssh: null, now })
        const row = yield* startSaved(id)
        return linkEntry(
          row ?? { id, name: info.host_name, mode: "outbound", url, token, ssh: null, uplink: false, mesh: true, last_seen: null, created_at: now },
          undefined,
        )
      }),
      addSsh: Effect.fn("Links.addSsh")(function* (given: string, sshPort: number, remotePort: number) {
        const target = checkTarget(given)
        if (typeof target !== "string") return yield* target
        if (!validPort(sshPort) || !validPort(remotePort)) return yield* new Invalid({ field: "ssh_port", reason: "ports are 1 to 65535" })
        const t = { target, ssh_port: sshPort, remote_port: remotePort }
        const details = yield* ssh.details(t, true)
        if (details.info.host_id === identity.hostId) return yield* new Invalid({ field: "target", reason: "that's this host" })
        const id = LinkId.make(details.info.host_id)
        yield* repo.upsert({ id, name: details.info.host_name, mode: "ssh", url: null, token: details.token, ssh: t, now: yield* nowTimestamp })
        yield* startSaved(id)
        return { id: details.info.host_id, name: details.info.host_name, started: details.started }
      }),
      sshKey: ssh.publicKey,
      update: Effect.fn("Links.update")(function* (id: LinkId, change: Change) {
        const row = yield* repo.get(id)
        if (row === null) return yield* new NotFound({ what: "host", id })
        const name = change.name?.trim() ?? ""
        if (name) yield* repo.rename(id, name)
        if (change.uplink !== undefined) yield* repo.setUplink(id, change.uplink)
        if (change.mesh !== undefined && change.mesh !== row.mesh && (row.mode === "outbound" || row.mode === "ssh" || row.mode === "inbound")) {
          yield* repo.setMesh(id, change.mesh)
          const now = yield* repo.get(id)
          if (row.mode === "inbound") {
            if (Option.isSome(yield* connections.live(id).pipe(Effect.option))) yield* connections.stop(id)
          } else if (now !== null) yield* connections.start(now)
        }
        return yield* connections.touch
      }),
      remove: Effect.fn("Links.remove")(function* (id: LinkId) {
        yield* connections.stop(id)
        yield* db.tx(Effect.flatMap(repo.delete(id), (n) => (n > 0 ? configs.emitChanged : Effect.void)))
        yield* connections.touch
      }),
      join: (url: string) =>
        Effect.succeed({
          hub_token: Redacted.value(identity.hubToken),
          host_token: Redacted.value(identity.token),
          command: `huntaway serve --hub ${url.trim().replace(/\/+$/, "")} --hub-token ${Redacted.value(identity.hubToken)}`,
        }),
      hello: Effect.fn("Links.hello")(function* (theirs: LinkHello) {
        if (theirs.host_id === identity.hostId) return yield* new LinkRefused({ reason: "that's this host" })
        return helloOf(yield* about.info)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
