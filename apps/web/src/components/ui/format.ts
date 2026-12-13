import { after } from "../../state/timers"

export function download(name: string, text: string, type: string) {
  const url = URL.createObjectURL(new Blob([text], { type }))
  const a = document.createElement("a")
  a.href = url
  a.download = name
  a.click()
  after("1 second", () => URL.revokeObjectURL(url))
}

export const cost = (n: number) => (!n ? null : n < 0.01 ? "<$0.01" : `$${n.toFixed(2)}`)
export const usd = (n: number, digits = 2) => (n > 0 && n < 0.01 ? "<$0.01" : `$${n.toFixed(digits)}`)
export const pct = (n: number, total?: number) => (total === undefined ? `${Math.round(n * 100)}%` : total ? `${Math.round((n / total) * 100)}%` : "0%")
export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
export const str = (v: unknown, fallback = "") => (typeof v === "string" ? v : fallback)
