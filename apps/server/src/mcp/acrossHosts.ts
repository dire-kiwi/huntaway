import { Effect } from "effect"
import { SecureRandom } from "effect/crypto"
import type { RemoteToolCall, ToolOutcome } from "@huntaway/contracts"
import { asciiLower } from "@huntaway/shared"
import { Identity } from "../platform/Identity.ts"
import { OtherHosts } from "./OtherHosts.ts"
import type { OtherHost } from "./OtherHosts.ts"
import { ToolError } from "./tool.ts"
import type { McpCaller } from "./tool.ts"

type Args = Readonly<Record<string, unknown>>

export const fansOut = (tool: string, args: Args): boolean =>
  tool === "list_projects" || tool === "list_pens" || (tool === "list_tasks" && (args["project_id"] === "all" || args["profile"] === "all"))

const named = (h: string) => (o: OtherHost) => o.id === h || asciiLower(o.name) === asciiLower(h)
const withoutHost = (args: Args): Args => Object.fromEntries(Object.entries(args).filter(([k]) => k !== "host"))
const offNote = (here: string, off: ReadonlyArray<readonly [string, string | null]>) =>
  off.length === 0
    ? ""
    : ` (${off
        .map(
          ([hub, reason]) =>
            reason ??
            `${hub} doesn't let this host's agents use its board; the user can switch on "Let this host's agents use this board" for ${here} in Settings → Hosts there`,
        )
        .join("; ")})`
const answered = (o: ToolOutcome): Effect.Effect<unknown, ToolError> =>
  o._tag === "Ok"
    ? Effect.succeed(o.value)
    : Effect.fail(o._tag === "Err" ? (o.not_found ? ToolError.notFound(o.message) : ToolError.other(o.message)) : ToolError.other(o.why ?? "not taken"))
const idOf = (item: unknown): string | null => {
  if (typeof item !== "object" || item === null || Array.isArray(item)) return null
  const id: unknown = Object.entries(item).find(([k]) => k === "id")?.[1]
  return typeof id === "string" ? id : null
}

export interface AcrossInput {
  readonly caller: McpCaller
  readonly tool: string
  readonly args: Args
  readonly local: (args: Args) => Effect.Effect<unknown, ToolError>
  readonly from: string | null
  readonly upById: boolean
}
export interface Across {
  readonly run: (input: AcrossInput) => Effect.Effect<unknown, ToolError>
}

export const makeAcross = Effect.gen(function* () {
  const others = yield* OtherHosts
  const { hostId, hostName } = yield* Identity
  const random = yield* SecureRandom.SecureRandom

  const isHere = (h: string) => h === hostId || asciiLower(h) === asciiLower(hostName)
  const linksFor = (from: string | null) => Effect.map(others.links, (all) => all.filter((l) => from === null || l.id !== from))
  const hubsFor = (from: string | null) => (from === null ? others.hubs : Effect.succeed<ReadonlyArray<OtherHost>>([]))

  const run = Effect.fnUntraced(function* (input: AcrossInput) {
    const { caller, tool, args, from } = input
    const remote = (a: Args, call_id: string | null): RemoteToolCall => ({
      profile: caller.profile.name,
      tool,
      args: a,
      call_id,
      hops: caller.hops,
      ...(caller.unlimited_hops ? { unlimited_hops: true } : {}),
    })
    const upId = input.upById ? Effect.succeed<string>(caller.call_id) : random.uuidV4()
    const down = (link: OtherHost) => link.call(remote(withoutHost(args), null))
    const up = (hub: OtherHost, id: string) => hub.call(remote(args, id))
    const here = input.local(args)

    const h = typeof args["host"] === "string" ? args["host"] : ""
    if (h !== "" && !isHere(h)) {
      const link = (yield* others.links).find(named(h))
      if (link !== undefined && from !== null && link.id === from)
        return yield* ToolError.other(
          `${h} is the host this call came up from (${link.name}), and ${hostName} doesn't pass calls back down: leave out host to use that host's own board`,
        )
      if (link !== undefined) return yield* answered(yield* down(link))
      const hubs = yield* hubsFor(from)
      const hub = hubs.find(named(h)) ?? hubs[0]
      if (hub === undefined) return yield* ToolError.other(`no linked host named ${h}`)
      const o = yield* up(hub, yield* upId)
      return o._tag === "Off" ? yield* ToolError.other(`no linked host named ${h}${offNote(hostName, [[hub.name, o.why]])}`) : yield* answered(o)
    }
    if (h !== "") return yield* here

    if (fansOut(tool, args)) {
      const all: Array<unknown> = []
      let missing: string | null = null
      const mine = yield* Effect.result(here)
      if (mine._tag === "Success") {
        if (Array.isArray(mine.success)) all.push(...mine.success)
      } else if (mine.failure.notFound) missing = mine.failure.message
      else return yield* mine.failure
      for (const link of yield* linksFor(from)) {
        const o = yield* down(link)
        if (o._tag === "Ok" && Array.isArray(o.value)) {
          all.push(...o.value)
          missing = null
        } else if (o._tag === "Err") yield* Effect.logDebug(`${tool} on ${link.name}: ${o.message}`)
      }
      const id = yield* upId
      for (const hub of yield* hubsFor(from)) {
        const o = yield* up(hub, id)
        if (o._tag === "Ok" && Array.isArray(o.value)) {
          const seen = new Set(all.map(idOf).filter((x) => x !== null))
          all.push(...o.value.filter((item) => !seen.has(idOf(item) ?? "")))
          missing = null
        } else if (o._tag === "Err") yield* Effect.logDebug(`${tool} on ${hub.name}: ${o.message}`)
      }
      return missing !== null && all.length === 0 ? yield* ToolError.notFound(`not found: ${missing}`) : all
    }

    const result = yield* Effect.result(here)
    if (result._tag === "Success") return result.success
    if (!result.failure.notFound) return yield* result.failure
    let refused: string | null = null
    for (const link of yield* linksFor(from)) {
      const o = yield* down(link)
      if (o._tag === "Ok") return o.value
      if (o._tag === "Err" && !o.not_found) refused ??= o.message
    }
    const off: Array<readonly [string, string | null]> = []
    for (const hub of yield* hubsFor(from)) {
      const o = yield* up(hub, yield* upId)
      if (o._tag === "Ok") return o.value
      if (o._tag === "Off") off.push([hub.name, o.why])
      else if (!o.not_found) refused ??= o.message
    }
    return refused !== null ? yield* ToolError.other(refused) : yield* ToolError.notFound(`not found: ${result.failure.message}${offNote(hostName, off)}`)
  })

  return { run } satisfies Across
})
