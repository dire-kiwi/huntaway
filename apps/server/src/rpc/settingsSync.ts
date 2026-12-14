import { Effect, Layer, Option, Stream } from "effect"
import { DeviceRpcs, External, HubHostRpcs, Invalid, LinkRpcs, PushRpcs, Session, SettingsSyncRpcs, ToolRpcs } from "@huntaway/contracts"
import { CopyConfig } from "../hosts/CopyConfig.ts"
import { Devices } from "../hosts/Devices.ts"
import { Discovery } from "../hosts/Discovery.ts"
import { HostTools } from "../hosts/HostTools.ts"
import { LinkConnections } from "../hosts/LinkConnections.ts"
import { Links } from "../hosts/Links.ts"
import { Relay } from "../hosts/Relay.ts"
import { SettingsSync } from "../hosts/SettingsSync.ts"
import { Uplink } from "../hosts/Uplink.ts"
import { Push } from "../push/Push.ts"
import { HostUpdates } from "../update/HostUpdates.ts"
import { notFound } from "./errors.ts"

export const SettingsSyncHandlers = SettingsSyncRpcs.toLayer(
  Effect.gen(function* () {
    const sync = yield* SettingsSync
    return SettingsSyncRpcs.of({
      "settingsSync.get": () => sync.status,
      "settingsSync.merge": ({ entries }) => Effect.map(sync.merge(entries), (merged) => ({ merged })),
      "settingsSync.resolve": ({ name, value }) => sync.resolve(name, value === undefined ? Option.none() : Option.some(value)),
    })
  }),
)

const subNotFound = notFound("subscription")
const NetworkExtras = HubHostRpcs.merge(LinkRpcs, DeviceRpcs, PushRpcs, ToolRpcs)
export const AllNetworkHandlers = Layer.merge(
  SettingsSyncHandlers,
  NetworkExtras.toLayer(
    Effect.gen(function* () {
      const links = yield* Links
      const relay = yield* Relay
      const hostUpdates = yield* HostUpdates
      const discovery = yield* Discovery
      const copyConfig = yield* CopyConfig
      const connections = yield* LinkConnections
      const uplink = yield* Uplink
      const devices = yield* Devices
      const push = yield* Push
      const tools = yield* HostTools
      return NetworkExtras.of({
        "hub.hosts.watch": () => links.watch,
        "hub.hosts.list": () => links.list,
        "hub.hosts.add": ({ url, token }) => links.add(url, token),
        "hub.hosts.addSsh": ({ target, ssh_port, remote_port }) => links.addSsh(target, ssh_port ?? 22, remote_port ?? 7879),
        "hub.hosts.sshKey": () => Effect.map(links.sshKey, (public_key) => ({ public_key })),
        "hub.hosts.join": ({ url }) => links.join(url),
        "hub.hosts.discover": () => discovery.discover,
        "hub.hosts.update": ({ id, name, uplink: u, mesh }) => links.update(id, { name, uplink: u, mesh }),
        "hub.hosts.remove": ({ id }) => links.remove(id),
        "hub.hosts.copyConfig": (input) => copyConfig.copy(input),
        "hub.hosts.pushUpdate": ({ id }) => hostUpdates.push(id),
        "hub.hosts.openRelay": ({ host_id, path, as }) =>
          Effect.flatMap(Session, (s) => Effect.map(relay.open(s, host_id, path ?? "/api/rpc", as), (ticket) => ({ ticket }))),
        "link.hello": (theirs) => links.hello(theirs),
        "link.attach": (hello, { client }) => Stream.unwrap(Effect.map(Effect.service(Session), (session) => connections.attach(hello, session, client))),
        "link.upcalls": (hello) => Stream.unwrap(Effect.map(Effect.service(Session), (session) => uplink.offer(hello, session))),
        "link.ticket": ({ path, session }, { client }) => Effect.map(relay.forDialIn(client, path, session), (ticket) => ({ ticket })),
        "link.upcallResult": (result) => Effect.flatMap(Effect.service(Session), (session) => uplink.answer(session, result)),
        "hub.devices.list": () => Effect.flatMap(Session, (s) => devices.list(s.device_id)),
        "hub.devices.startPairing": () => devices.startPairing,
        "hub.devices.stopPairing": () => devices.stopPairing,
        "hub.devices.revoke": ({ id }) => devices.revoke(id),
        "hub.devices.unpair": () =>
          Effect.gen(function* () {
            const s = yield* Session
            if (s.kind !== "device" || s.device_id === null || s.via_link !== null)
              return yield* new Invalid({ field: "session", reason: "only a device paired with this board unpairs itself" })
            return yield* devices.revoke(s.device_id)
          }),
        "hub.push.info": () => push.info,
        "hub.push.subscribe": (input) => push.subscribe(input),
        "hub.push.update": ({ id, name, events }) => push.update(id, { name, events }).pipe(Effect.catchTag("SubscriptionNotFound", subNotFound)),
        "hub.push.unsubscribe": ({ id }) => push.unsubscribe(id).pipe(Effect.catchTag("SubscriptionNotFound", subNotFound)),
        "hub.push.test": ({ id }) =>
          push
            .test(id)
            .pipe(Effect.catchTags({ SubscriptionNotFound: subNotFound, PushFailed: (e) => Effect.fail(new External({ service: "push", reason: e.reason })) })),
        "tools.call": (payload, { client }) => Effect.flatMap(Effect.service(Session), (session) => tools.call(payload, session, client)),
      })
    }),
  ),
)
