export const lines = (s: string): Array<string> => {
  const out = s.split("\n").map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  if (out.length > 0 && out[out.length - 1] === "") out.pop()
  return out
}

const trimSlashes = (p: string): string => {
  let s = p.replace(/\/+/g, "/")
  while (s.length > 1 && s.endsWith("/")) s = s.slice(0, -1)
  return s
}

export const pathStartsWith = (p: string, base: string): boolean => {
  const a = trimSlashes(p)
  const b = trimSlashes(base)
  if (b === "") return p.startsWith("/") === base.startsWith("/") || a === ""
  return a === b || a.startsWith(b === "/" ? "/" : `${b}/`)
}

export const stripPathPrefix = (p: string, base: string): string | null => {
  if (!pathStartsWith(p, base)) return null
  const a = trimSlashes(p)
  const b = trimSlashes(base)
  return a === b ? "" : a.slice(b === "/" ? 1 : b.length + 1)
}

export const samePath = (a: string, b: string): boolean => trimSlashes(a) === trimSlashes(b)

export const plural = (n: string): string => (n === "1" ? "" : "s")

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const truncate = (text: string, max: number): string => {
  const bytes = encoder.encode(text)
  if (bytes.length <= max) return text
  let end = max
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--
  return `${decoder.decode(bytes.subarray(0, end))}\n… [truncated ${bytes.length - end} bytes]`
}

export const expandHome = (path: string, home: string): string => (path === "~" ? home : path.startsWith("~/") ? `${home}${path.slice(1)}` : path)
