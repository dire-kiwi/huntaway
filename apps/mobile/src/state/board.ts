import { useAtomValue } from "@effect/atom-react"
import { type Board, boardAtom, boardHosts, callHub, type HostProject, query, serverUrlAtom, tokenAtom } from "@huntaway/client"
import { Health } from "@huntaway/contracts"
import { Effect, Exit, Option, Stream } from "effect"
import { FetchHttpClient, HttpClient, HttpClientResponse } from "effect/http"
import { AsyncResult, Atom } from "effect/reactivity"
import Constants from "expo-constants"
import * as Network from "expo-network"
import { router } from "expo-router"
import { Linking, Platform } from "react-native"
import { type HostPrompts, inboxItems, needsAnswer } from "../logic/board"
import { addFound, type BoardLink, candidates, type FoundBoard, foundBoard, rpcUrl } from "../logic/connect"
import { messageLink, openable, type PageRef, pagePath, type Target } from "../logic/pages"
import { errorText, exitError, load, registry, runExit, save } from "./core"

const PROFILE_KEY = "huntaway.profile"
const URL_KEY = "huntaway.url"
const TOKEN_KEY = "huntaway.token"

export const useBoard = <T>(selector: (b: Board) => T): T => useAtomValue(boardAtom, selector)
export const pickedProfileAtom: Atom.Writable<string | null> = Atom.make<string | null>(null).pipe(Atom.keepAlive)
export const shownProjectAtom: Atom.Writable<string | null> = Atom.make<string | null>(null).pipe(Atom.keepAlive)
export const askedLinkAtom: Atom.Writable<string | null> = Atom.make<string | null>(null).pipe(Atom.keepAlive)
export const profileNames = (b: Pick<Board, "profiles">): ReadonlyArray<string> => [...new Set(b.profiles.map((p) => p.name))]
export const shownProfile = (names: ReadonlyArray<string>, picked: string | null): string | null =>
  picked !== null && names.includes(picked) ? picked : (names[0] ?? null)
export const useProfile = (): string | null => shownProfile(useBoard(profileNames), useAtomValue(pickedProfileAtom))
export const projectKey = (p: Pick<HostProject, "host_id" | "id">): string => `${p.host_id}/${p.id}`

export const pickProfile = (name: string): void => {
  registry.set(pickedProfileAtom, name)
  void save(PROFILE_KEY, name)
}

export const startProfile = (): void => {
  void load(PROFILE_KEY).then((name) => {
    if (name !== null && registry.get(pickedProfileAtom) === null) registry.set(pickedProfileAtom, name)
  })
}

export const projectsOf = (b: Pick<Board, "profiles" | "projects">, name: string | null): ReadonlyArray<HostProject> => {
  const ids = new Set(b.profiles.filter((p) => p.name === name).map((p) => `${p.host_id}/${p.id}`))
  return b.projects.filter((p) => ids.has(`${p.host_id}/${p.profile_id}`))
}

const noPrompts: HostPrompts["prompts"] = []
const promptsAtom = Atom.make((get): ReadonlyArray<HostPrompts> =>
  boardHosts(get(boardAtom).hosts).map((h) => ({
    host_id: h.id,
    prompts: AsyncResult.getOrElse(get(query("permissions.pending", h.id, {}, { refresh: "5 seconds" })), () => noPrompts),
  })),
)
export const inboxAtom = Atom.make((get) => inboxItems(Object.values(get(boardAtom).tasks), get(promptsAtom)))
export const inboxCountAtom = Atom.make((get) => get(inboxAtom).filter(needsAnswer).length)

export type Connection = { readonly _tag: "loading" } | { readonly _tag: "none" } | { readonly _tag: "board"; readonly link: BoardLink }
export const connectionAtom: Atom.Writable<Connection> = Atom.make<Connection>({ _tag: "loading" }).pipe(Atom.keepAlive)

const useLink = (link: BoardLink | null): void => {
  registry.set(serverUrlAtom, link === null ? "" : rpcUrl(link.url))
  registry.set(tokenAtom, link?.token ?? "")
}

export const startConnection = (): void => {
  void Promise.all([load(URL_KEY), load(TOKEN_KEY)]).then(([url, token]) => {
    const link = url === null || token === null ? null : { url, token }
    useLink(link)
    registry.set(connectionAtom, link === null ? { _tag: "none" } : { _tag: "board", link })
  })
}

export function connect(link: BoardLink, done: (why: string | null) => void, pin: string | null = null): void {
  const before = registry.get(connectionAtom)
  const unanswered = `${link.url} didn't answer. Is the address right, and is the phone on its network?`
  useLink(link)
  const check = Effect.gen(function* () {
    yield* callHub("public.health", undefined)
    if (pin !== null) {
      const name = Constants.deviceName ?? (Platform.OS === "web" ? "Browser" : "Phone")
      return (yield* callHub("public.pair", { pin, name }).pipe(
        Effect.mapError((e) => (e._tag === "Invalid" || e._tag === "Unavailable" ? e.reason : errorText(e))),
      )).token
    }
    if (link.token !== "") return link.token
    const open = yield* callHub("public.openToken", undefined).pipe(Effect.option)
    if (open._tag === "None") return yield* Effect.fail("This board needs its token: copy its link from Settings → Network access on the board.")
    return open.value.token
  }).pipe(Effect.timeoutOrElse({ duration: "10 seconds", orElse: () => Effect.fail(unanswered) }))
  runExit(check, (exit) => {
    if (Exit.isFailure(exit)) {
      useLink(before._tag === "board" ? before.link : null)
      const why = Exit.findErrorOption(exit)
      const detail = exitError(exit)
      return done(why._tag === "Some" && typeof why.value === "string" ? why.value : detail ? `${unanswered} (${detail})` : unanswered)
    }
    const kept = { url: link.url, token: exit.value }
    useLink(kept)
    registry.set(connectionAtom, { _tag: "board", link: kept })
    void Promise.all([save(URL_KEY, kept.url), save(TOKEN_KEY, kept.token)]).then(() => done(null))
  })
}

export const disconnect = (done: () => void): void =>
  runExit(callHub("hub.devices.unpair", undefined).pipe(Effect.timeout("3 seconds"), Effect.ignore), () => {
    useLink(null)
    registry.set(connectionAtom, { _tag: "none" })
    void Promise.all([save(URL_KEY, null), save(TOKEN_KEY, null)]).then(done)
  })

const httpRuntime = Atom.runtime(FetchHttpClient.layer)
const ownAddress: Effect.Effect<string | null> =
  Platform.OS === "web"
    ? Effect.succeed(null)
    : Effect.tryPromise({ try: () => Network.getIpAddressAsync(), catch: () => "no address" }).pipe(Effect.orElseSucceed(() => null))
const extraHosts: ReadonlyArray<string> = Platform.OS === "web" ? ["127.0.0.1"] : Platform.OS === "android" ? ["10.0.2.2"] : []

const probe = (url: string) =>
  HttpClient.get(`${url}/api/health`).pipe(
    Effect.flatMap(HttpClientResponse.filterStatusOk),
    Effect.flatMap(HttpClientResponse.schemaBodyJson(Health)),
    Effect.map((h) => foundBoard(url, h)),
    Effect.timeoutOption("1500 millis"),
    Effect.map(Option.getOrNull),
    Effect.orElseSucceed((): FoundBoard | null => null),
  )

export const boardsOnNetworkAtom = Atom.family((port: number) =>
  httpRuntime.atom(
    Stream.fromEffect(ownAddress).pipe(
      Stream.flatMap((ip) => Stream.fromIterable(candidates(ip, extraHosts, port)), { concurrency: 1 }),
      Stream.mapEffect(probe, { concurrency: 32 }),
      Stream.filter((found): found is FoundBoard => found !== null),
      Stream.scan((): ReadonlyArray<FoundBoard> => [], addFound),
    ),
  ),
)

export const openTask = (host: string, id: string): void => router.push({ pathname: "/task/[host]/[id]", params: { host, id } })
export const openPage = (page: PageRef): void => router.push({ pathname: "/page", params: { plugin: page.plugin, path: page.path, search: page.search } })
export const openInBrowser = (url: string): void => {
  if (openable(url)) void Linking.openURL(url).catch(() => undefined)
}
export const param = (v: string | ReadonlyArray<string> | undefined): string => (typeof v === "string" ? v : (v?.[0] ?? ""))
const outside = (url: string, ask: boolean): void => (ask ? registry.set(askedLinkAtom, url) : openInBrowser(url))

export function openTarget(target: Target, options: { readonly ask: boolean; readonly host?: string }): void {
  const board = registry.get(boardAtom)
  switch (target.kind) {
    case "task": {
      const host = board.tasks[target.id]?.host_id ?? options.host ?? board.localHostId
      if (host !== null) openTask(host, target.id)
      return
    }
    case "page": {
      const home = target.plugin === "docs" && target.search === "" ? board.profiles.find((p) => p.id === pagePath(target.path)) : undefined
      if (home === undefined) return openPage(target)
      pickProfile(home.name)
      if (router.canDismiss()) router.dismissAll()
      return router.navigate("/docs")
    }
    case "web": {
      const conn = registry.get(connectionAtom)
      if (conn._tag === "board") outside(`${conn.link.url}${target.path}`, options.ask)
      return
    }
    case "external":
      return outside(target.url, options.ask)
  }
}

export function openMessageLink(link: string): boolean {
  const conn = registry.get(connectionAtom)
  const target = messageLink(link, conn._tag === "board" ? conn.link.url : "")
  if (target === null) return false
  openTarget(target, { ask: false })
  return target.kind === "task" || target.kind === "page"
}
