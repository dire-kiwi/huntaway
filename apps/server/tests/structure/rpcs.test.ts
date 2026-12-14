import { Context } from "effect"
import { describe, expect, it } from "vite-plus/test"
import { Auth, HostRpcs as HostOnlyRpcs, HubRpcs, LinkRpcs, PublicRpcs, RequiredScope } from "@huntaway/contracts"
import { Served } from "../../src/Main.ts"
import { child, isTest, listFiles, nameOf, parse, parseFailure, walk } from "./sources.ts"

const handlerKeys = (): ReadonlySet<string> => {
  const keys = new Set<string>()
  for (const path of listFiles("apps/server/src/rpc").filter((f) => !isTest(f))) {
    const { program } = parse(path)
    if (program === undefined) continue
    walk(program, (node) => {
      const key = node.type === "Property" || node.type === "MethodDefinition" ? nameOf(child(node, "key")) : undefined
      if (key !== undefined) keys.add(key)
      return true
    })
  }
  return keys
}

const failing = (checks: ReadonlyArray<readonly [boolean, string]>) => checks.filter(([fails]) => fails).map(([, msg]) => msg)
const behindAuth = (middlewares: ReadonlySet<unknown>) => middlewares.has(Auth)

const HostRpcs = HostOnlyRpcs.merge(HubRpcs, LinkRpcs)
const hostTags = new Set(HostRpcs.requests.keys())
const publicTags = new Set(PublicRpcs.requests.keys())
const unserved = [...hostTags].filter((tag) => !Served.requests.has(tag))

describe("RPCs", () => {
  it("every HostRpcs RPC states its scope and goes through Auth", () => {
    expect(
      [...HostRpcs.requests.values()].flatMap((rpc) =>
        failing([
          [Context.get(rpc.annotations, RequiredScope) === null, `${rpc._tag}: no RequiredScope annotation`],
          [!behindAuth(rpc.middlewares), `${rpc._tag}: not behind the Auth middleware`],
        ]),
      ),
    ).toEqual([])
  })

  it("PublicRpcs needs no session", () => {
    expect(
      [...PublicRpcs.requests.values()].flatMap((rpc) =>
        failing([
          [!rpc._tag.startsWith("public."), `${rpc._tag}: a public RPC is named public.*`],
          [Context.get(rpc.annotations, RequiredScope) !== null, `${rpc._tag}: a public RPC needs no scope`],
          [behindAuth(rpc.middlewares), `${rpc._tag}: a public RPC is not behind Auth`],
        ]),
      ),
    ).toEqual([])
  })

  it("every RPC served is in the contract and has a handler under apps/server/src/rpc/", () => {
    const keys = handlerKeys()
    expect(
      listFiles("apps/server/src/rpc")
        .flatMap((path) => parseFailure(parse(path)))
        .concat(
          [...Served.requests.keys()].flatMap((tag) =>
            failing([
              [!hostTags.has(tag) && !publicTags.has(tag), `${tag}: served but in neither HostRpcs, HubRpcs, LinkRpcs nor PublicRpcs`],
              [!keys.has(tag), `${tag}: served with no handler key "${tag}" under apps/server/src/rpc/`],
            ]),
          ),
        ),
    ).toEqual([])
  })

  if (unserved.length > 0) {
    describe("HostRpcs not served yet", () => {
      for (const tag of unserved) it.todo(tag)
    })
  }
})
