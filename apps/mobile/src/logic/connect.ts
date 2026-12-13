import { Capability, type Health, PIN_DIGITS } from "@huntaway/contracts"

export type BoardLink = { readonly url: string; readonly token: string }
export type FoundBoard = { readonly url: string; readonly name: string; readonly hostId: string; readonly pairs: boolean }

export const BOARD_PORT = 7879
const LINK = /^(?:([a-z][a-z0-9+.-]*):\/\/)?([^/?#\s]*)([^?#\s]*)(?:\?([^#\s]*))?(?:#\S*)?$/i
const HOST = /^(?:\[[0-9a-f:.]+\]|[a-z0-9._~%-]+)(?::(\d{1,5}))?$/i
const OCTET = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)$/
const PIN_RE = new RegExp(`^\\d{${PIN_DIGITS}}$`)

const tokenIn = (query: string): string => {
  for (const pair of query.split("&")) {
    const [name = "", value = ""] = pair.split("=")
    if (name === "token") {
      try {
        return decodeURIComponent(value.replaceAll("+", " "))
      } catch {
        return value
      }
    }
  }
  return ""
}

export function parseBoardLink(text: string): BoardLink | { readonly error: string } {
  const given = text.trim()
  if (given === "") return { error: "Give the board's address." }
  const m = LINK.exec(given)
  if (!m) return { error: "That isn't an address." }
  const [, scheme = "http", host = "", , query = ""] = m
  const protocol = scheme.toLowerCase()
  if (protocol !== "http" && protocol !== "https") return { error: "A board's address starts with http:// or https://." }
  if (host === "") return { error: "That address has no host." }
  const port = HOST.exec(host)
  if (!port || (port[1] !== undefined && Number(port[1]) > 65_535)) return { error: "That isn't an address." }
  return { url: `${protocol}://${host.toLowerCase()}`, token: tokenIn(query) }
}

export const rpcUrl = (url: string): string => `${url.replace(/^http/i, "ws")}/api/rpc`
export const insecure = (url: string): boolean =>
  url.startsWith("http://") && !["localhost", "127.0.0.1", "[::1]", "10.0.2.2"].includes(url.slice(7).replace(/:\d+$/, ""))

const octets = (ip: string): readonly [number, number, number, number] | null => {
  const parts = ip.trim().split(".")
  if (parts.length !== 4 || !parts.every((p) => OCTET.test(p))) return null
  const [a = 0, b = 0, c = 0, d = 0] = parts.map(Number)
  return [a, b, c, d]
}

export const isPrivateLan = (ip: string): boolean => {
  const o = octets(ip)
  return o !== null && (o[0] === 10 || (o[0] === 172 && o[1] >= 16 && o[1] <= 31) || (o[0] === 192 && o[1] === 168))
}

export function neighbours(ip: string): ReadonlyArray<string> {
  const o = octets(ip)
  if (o === null || !isPrivateLan(ip)) return []
  const [a, b, c, own] = o
  return Array.from({ length: 254 }, (_, i) => i + 1)
    .filter((d) => d !== own)
    .toSorted((x, y) => Math.abs(x - own) - Math.abs(y - own) || x - y)
    .map((d) => `${a}.${b}.${c}.${d}`)
}

export const candidates = (ip: string | null, extra: ReadonlyArray<string>, port: number): ReadonlyArray<string> =>
  [...new Set([...extra, ...(ip === null ? [] : neighbours(ip))])].map((host) => `http://${host}:${port}`)

export const parsePort = (text: string): number | null => {
  const t = text.trim()
  const n = /^\d{1,5}$/.test(t) ? Number(t) : 0
  return n >= 1 && n <= 65_535 ? n : null
}

export const foundBoard = (url: string, health: Health): FoundBoard => ({
  url,
  name: health.name ?? url.replace(/^https?:\/\//, ""),
  hostId: health.host_id,
  pairs: health.capabilities.includes(Capability.devicePairing),
})

export const pinOf = (text: string): string | null => {
  const digits = text.replace(/[\s-]/g, "")
  return PIN_RE.test(digits) ? digits : null
}

export const addFound = (found: ReadonlyArray<FoundBoard>, board: FoundBoard): ReadonlyArray<FoundBoard> =>
  found.some((f) => f.hostId === board.hostId) ? found : [...found, board]
