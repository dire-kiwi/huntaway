const lines = (s: string): ReadonlyArray<string> => {
  if (s === "") return []
  const out = s.split("\n").map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  if (s.endsWith("\n")) out.pop()
  return out
}

export const quote = (s: string): string =>
  lines(s)
    .map((l) => `> ${l}`)
    .join("\n")

export const cutChars = (s: string, n: number): string => {
  const chars = Array.from(s)
  return chars.length > n ? `${chars.slice(0, n).join("")} [...]` : s
}

export const clip = (s: string, n: number, end: boolean): string => {
  const chars = Array.from(s)
  if (chars.length <= n) return s
  return end ? `[...] ${chars.slice(chars.length - n).join("")}` : `${chars.slice(0, n).join("")} [...]`
}
