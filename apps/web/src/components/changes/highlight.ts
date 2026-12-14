import { useEffect, useMemo, useState, type CSSProperties } from "react"
import type { FileDiff } from "./diffs"

export type Run = [length: number, style: number]
export type FileRuns = (Run[] | undefined)[][]
export const MAX_LINES = 5000
export const MAX_FILE_LINES = 20_000

const mapGroups = (groups: ReadonlyArray<readonly [string, string]>, same = ""): Record<string, string> => {
  const out: Record<string, string> = {}
  for (const s of same ? same.split(" ") : []) out[s] = s
  for (const [lang, keys] of groups) for (const k of keys.split(" ")) out[k] = lang
  return out
}

const BY_EXT = mapGroups(
  [
    ["typescript", "ts mts cts"],
    ["javascript", "js mjs cjs"],
    ["jsonc", "jsonc json5"],
    ["rust", "rs"],
    ["python", "py pyi"],
    ["kotlin", "kt kts"],
    ["c", "c h"],
    ["cpp", "cc cpp cxx hpp hh hxx"],
    ["csharp", "cs"],
    ["ruby", "rb"],
    ["html", "html htm"],
    ["markdown", "md markdown"],
    ["yaml", "yaml yml"],
    ["shellscript", "sh bash zsh"],
    ["powershell", "ps1"],
    ["make", "mk"],
    ["xml", "xml svg plist"],
    ["ini", "ini cfg"],
    ["graphql", "graphql gql"],
    ["elixir", "ex exs"],
    ["haskell", "hs"],
    ["terraform", "tf"],
    ["diff", "diff patch"],
    ["julia", "jl"],
    ["clojure", "clj"],
    ["perl", "pl pm"],
    ["solidity", "sol"],
    ["groovy", "groovy gradle"],
    ["dotenv", "env"],
  ],
  "tsx jsx json go java swift php css scss less toml sql fish vue svelte astro lua proto scala dart zig nix hcl r elm cmake prisma nginx",
)

const BY_NAME = mapGroups([
  ["docker", "dockerfile containerfile"],
  ["make", "makefile gnumakefile"],
  ["just", "justfile"],
  ["cmake", "cmakelists.txt"],
  ["toml", "cargo.lock poetry.lock uv.lock"],
  ["shellscript", ".bashrc .zshrc .profile .bash_profile pkgbuild"],
  ["dotenv", ".env"],
  ["nginx", "nginx.conf"],
])

const GRAMMARS = new Set([...Object.values(BY_EXT), ...Object.values(BY_NAME)])

export function langFor(path: string): string | null {
  const name = (path.split("/").pop() ?? "").toLowerCase()
  if (BY_NAME[name]) return BY_NAME[name]
  if (/^dockerfile\.|\.dockerfile$/.test(name)) return "docker"
  if (name.startsWith(".env.")) return "dotenv"
  const dot = name.lastIndexOf(".")
  return dot > 0 ? (BY_EXT[name.slice(dot + 1)] ?? null) : null
}

export function fenceLang(info: string | null | undefined): string | null {
  const name = (info ?? "").trim().toLowerCase()
  return name === "" ? null : GRAMMARS.has(name) ? name : (BY_EXT[name] ?? BY_NAME[name] ?? null)
}

export interface Sides {
  texts: string[]
  at: [text: number, line: number][][]
}

const sidesCache = new WeakMap<FileDiff, Sides>()
export function sidesOf(file: FileDiff): Sides {
  let s = sidesCache.get(file)
  if (s) return s
  const texts: string[] = []
  const at: [number, number][][] = []
  file.hunks.forEach((h, hi) => {
    const old: string[] = []
    const neu: string[] = []
    at.push(
      h.lines.map((l): [number, number] => {
        if (l.kind === "-") return [2 * hi, old.push(l.text) - 1]
        if (l.kind === " ") old.push(l.text)
        return [2 * hi + 1, neu.push(l.text) - 1]
      }),
    )
    texts.push(old.join("\n"), neu.join("\n"))
  })
  sidesCache.set(file, (s = { texts, at }))
  return s
}

export function highlightable(file: FileDiff): string | null {
  if (file.binary || file.combined || !file.hunks.length) return null
  const lang = langFor(file.path)
  return lang && file.hunks.reduce((n, h) => n + h.lines.length, 0) <= MAX_LINES ? lang : null
}

let worker: Worker | null = null
let failed = false
let seq = 0
const waiting = new Map<number, (lines: Run[][][] | null) => void>()
let styles: string[] = []
const css: CSSProperties[] = []

function call(lang: string, texts: string[]): Promise<Run[][][] | null> {
  if (failed) return Promise.resolve(null)
  if (!worker) {
    try {
      worker = new Worker(new URL("./highlight.worker.ts", import.meta.url), { type: "module" })
    } catch {
      failed = true
      return Promise.resolve(null)
    }
    worker.addEventListener("message", (e: MessageEvent<{ id: number; lines?: Run[][][]; styles?: string[] }>) => {
      const { id, lines, styles: s } = e.data
      if (s) styles = s
      waiting.get(id)?.(lines ?? null)
      waiting.delete(id)
    })
    worker.addEventListener("error", () => {
      failed = true
      for (const done of waiting.values()) done(null)
      waiting.clear()
    })
  }
  const id = ++seq
  const { promise, resolve } = Promise.withResolvers<Run[][][] | null>()
  waiting.set(id, resolve)
  worker.postMessage({ id, lang, texts }, { transfer: [] })
  return promise
}

const cache = new Map<string, Run[][]>()
const CACHE_SIZE = 600
const cacheKey = (lang: string, text: string) => `${lang}\0${text}`
function cached(lang: string, text: string) {
  const k = cacheKey(lang, text)
  const v = cache.get(k)
  if (v) {
    cache.delete(k)
    cache.set(k, v)
  }
  return v
}

function fromCache(file: FileDiff, lang: string): FileRuns | null {
  const { texts, at } = sidesOf(file)
  const done = texts.map((t) => (t ? cached(lang, t) : []))
  if (done.some((d) => !d)) return null
  return at.map((lines) => lines.map(([t, l]) => done[t]?.[l] ?? []))
}

function highlightTexts(lang: string, todo: string[]): Promise<boolean> {
  return call(lang, todo).then((lines) => {
    if (!lines) return false
    todo.forEach((t, i) => {
      const r = lines[i]
      if (r) cache.set(cacheKey(lang, t), r)
    })
    for (const k of cache.keys()) {
      if (cache.size <= CACHE_SIZE) break
      cache.delete(k)
    }
    return true
  })
}

export function runStyle(i: number): CSSProperties | undefined {
  if (css[i]) return css[i]
  const s = styles[i]
  if (!s) return undefined
  const [color, fs] = s.split("|")
  const f = Number(fs ?? 0) || 0
  return (css[i] = { color, fontStyle: f & 1 ? "italic" : undefined, fontWeight: f & 2 ? 600 : undefined })
}

export function useHighlight(file: FileDiff | null, on = true): FileRuns | null {
  const lang = useMemo(() => (file ? highlightable(file) : null), [file])
  const [ready, setReady] = useState(0)
  const runs = useMemo(() => (file && lang && ready >= 0 ? fromCache(file, lang) : null), [file, lang, ready])
  useEffect(() => {
    if (!file || !lang || !on || runs) return undefined
    const todo = [...new Set(sidesOf(file).texts.filter((t) => t && !cached(lang, t)))]
    let stale = false
    void (todo.length ? highlightTexts(lang, todo) : Promise.resolve(true)).then((ok) => {
      if (ok && !stale) setReady((n) => n + 1)
    })
    return () => {
      stale = true
    }
  }, [file, lang, on, runs])
  return runs
}

function useCachedHighlight(lang: string | null, text: string | null): Run[][] | null {
  const [ready, setReady] = useState(0)
  const runs = useMemo(() => (lang && text !== null && ready >= 0 ? (cached(lang, text) ?? null) : null), [lang, text, ready])
  useEffect(() => {
    if (!lang || text === null || runs) return undefined
    let stale = false
    void highlightTexts(lang, [text]).then((ok) => {
      if (ok && !stale) setReady((n) => n + 1)
    })
    return () => {
      stale = true
    }
  }, [lang, text, runs])
  return runs
}

export function useTextHighlight(path: string, text: string | null, lineCount: number): Run[][] | null {
  const lang = useMemo(() => (text !== null && lineCount <= MAX_FILE_LINES ? langFor(path) : null), [path, text, lineCount])
  return useCachedHighlight(lang, text)
}

export function useCodeHighlight(lang: string | null, text: string): Run[][] | null {
  return useCachedHighlight(lang !== null && text.split("\n").length <= MAX_FILE_LINES ? lang : null, text)
}
