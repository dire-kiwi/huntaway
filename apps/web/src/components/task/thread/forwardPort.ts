export type DesktopForward = { readonly url: string } | { readonly error: string }
export const forwardCommand = (address: string, port: number) => `tailcat forward ${address} ${port}`

export function desktopForwards(): boolean {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  return typeof bridge === "object" && bridge !== null && typeof Reflect.get(bridge, "forwardPort") === "function"
}

const answerOf = (answer: unknown): DesktopForward => {
  if (typeof answer === "object" && answer !== null) {
    const url: unknown = Reflect.get(answer, "url")
    if (typeof url === "string") return { url }
    const error: unknown = Reflect.get(answer, "error")
    if (typeof error === "string") return { error }
  }
  return { error: "The desktop app didn't say where it forwarded the port." }
}

export function desktopForward(address: string, port: number, host: string): Promise<DesktopForward | null> {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  const forward: unknown = typeof bridge === "object" && bridge !== null ? Reflect.get(bridge, "forwardPort") : undefined
  if (typeof forward !== "function") return Promise.resolve(null)
  return Promise.resolve()
    .then((): unknown => Reflect.apply(forward, bridge, [address, port, host]))
    .then(answerOf, (e: unknown) => ({ error: e instanceof Error ? e.message : String(e) }))
}

export const onTaskHost = (taskHost: string, localHostId: string | null, appServerHere: boolean): boolean => appServerHere && taskHost === localHostId
