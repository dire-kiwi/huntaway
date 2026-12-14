import { Context, Effect, Layer, Schema } from "effect"
import { Invalid, LinkId, NotFound, Unavailable } from "@huntaway/contracts"
import type { AgentConfig, AgentConfigId, Conflict, CopyConfig as CopyConfigPayload, HostOffline, NewAgentConfig } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { ConfigArchives } from "../profiles/ConfigArchives.ts"
import { LinkConnections } from "./LinkConnections.ts"

interface ConfigHost {
  readonly name: string
  readonly configs: Effect.Effect<ReadonlyArray<AgentConfig>, Unavailable>
  readonly create: (config: NewAgentConfig) => Effect.Effect<AgentConfig, Invalid | Unavailable>
  readonly exportArchive: (id: AgentConfigId) => Effect.Effect<{ readonly archive: string; readonly files: ReadonlyArray<string> }, Invalid | Unavailable>
  readonly importArchive: (id: AgentConfigId, archive: string, overwrite: boolean) => Effect.Effect<void, Invalid | Unavailable>
}

const unavailable = (host: string) => (e: { readonly message: string; readonly _tag: string }) =>
  new Unavailable({ what: `the agent configs on ${host}`, reason: e.message || e._tag })
const tar = (e: { readonly reason: string }) => Effect.fail(new Unavailable({ what: "tar", reason: e.reason }))
const gone = (e: { readonly id: string }) => Effect.fail(new Unavailable({ what: "agent config", reason: `${e.id} was deleted meanwhile` }))
const inUse = (e: Conflict) => Effect.fail(new Invalid({ field: "overwrite", reason: e.detail }))

export class CopyConfig extends Context.Service<CopyConfig>()("huntaway-server/hosts/CopyConfig", {
  make: Effect.gen(function* () {
    const identity = yield* Identity
    const configs = yield* AgentConfigs
    const connections = yield* LinkConnections
    const archives = yield* ConfigArchives

    const local: ConfigHost = {
      name: identity.hostName,
      configs: configs.list,
      create: configs.create,
      exportArchive: (config) => archives.exportArchive(config).pipe(Effect.catchTags({ AgentConfigNotFound: gone, ArchiveUnavailable: tar })),
      importArchive: (config, archive, overwrite) =>
        archives
          .importArchive(config, archive, overwrite)
          .pipe(Effect.catchTags({ AgentConfigNotFound: gone, ArchiveUnavailable: tar, Conflict: inUse }), Effect.asVoid),
    }

    const hostOf = (id: string): Effect.Effect<ConfigHost, HostOffline> =>
      id === identity.hostId
        ? Effect.succeed(local)
        : Effect.map(connections.live(LinkId.make(id)), (live) => {
            const name = live.hello.name
            const mapErr = (e: Invalid | { readonly message: string; readonly _tag: string }): Invalid | Unavailable =>
              Schema.is(Invalid)(e) ? e : unavailable(name)(e)
            return {
              name,
              configs: live.client("configs.list", undefined).pipe(Effect.mapError(unavailable(name))),
              create: (config) =>
                live.client("configs.create", { config }).pipe(
                  Effect.catchTag("Conflict", (e) => Effect.fail(new Invalid({ field: "config", reason: e.detail }))),
                  Effect.mapError(mapErr),
                ),
              exportArchive: (config) => live.client("configs.exportArchive", { id: config }).pipe(Effect.mapError(mapErr)),
              importArchive: (config, archive, overwrite) =>
                live
                  .client("configs.importArchive", { id: config, archive, overwrite })
                  .pipe(Effect.catchTag("Conflict", inUse), Effect.mapError(mapErr), Effect.asVoid),
            } satisfies ConfigHost
          })

    return {
      copy: Effect.fn("CopyConfig.copy")(function* (input: typeof CopyConfigPayload.Type) {
        if (input.from_host === input.to_host) return yield* new Invalid({ field: "to_host", reason: "pick two different hosts" })
        const name = input.config
        if (name === undefined)
          return yield* new Invalid({
            field: "config",
            reason: input.profile === undefined ? "config is required" : "copy the profile's agent config instead: profiles keep no login of their own",
          })
        const from = yield* hostOf(input.from_host)
        const to = yield* hostOf(input.to_host)
        const source = (yield* from.configs).find((c) => c.name === name)
        if (source === undefined) return yield* new NotFound({ what: `agent config on ${from.name}`, id: name })
        const exported = yield* from.exportArchive(source.id)
        const existing = (yield* to.configs).find((c) => c.name === name)
        const target =
          existing ??
          (yield* to.create({
            name,
            config_dir: input.config_dir?.trim() ? input.config_dir : source.config_dir,
            agent: source.agent,
            ...(source.command == null ? {} : { command: source.command }),
          }))
        yield* to.importArchive(target.id, exported.archive, input.overwrite === true)
        return { ok: true, files: exported.files }
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
