import type { Agent } from "@huntaway/contracts"
import { nowMillis } from "../../state/clock"

export interface HarnessConfig {
  id: string
  name: string
  agent: Agent
  models: { id: string; label: string }[]
}

export interface Harness {
  config: string
  model: string
}

export interface HarnessWord {
  word: string
  harness: Harness
  label: string
}

export const CODEX_MODEL_ALIASES = ["sol", "astra", "terra", "luna"]

function modelWords(c: HarnessConfig) {
  const models = c.models.map((m) => ({ ...m, word: m.id }))
  if (c.agent !== "codex") return models
  for (const alias of CODEX_MODEL_ALIASES) {
    const latest = c.models
      .filter((m) => new RegExp(`^gpt-\\d+(?:\\.\\d+)*-${alias}$`, "i").test(m.id))
      .toSorted((a, b) => b.id.localeCompare(a.id, "en", { numeric: true }))[0]
    if (latest && !models.some((m) => m.word.toLowerCase() === alias)) {
      models.push({ id: latest.id, word: alias, label: `${alias.charAt(0).toUpperCase() + alias.slice(1)} (latest · ${latest.id})` })
    }
  }
  return models
}

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "") || "config"

export function harnessWords(configs: HarnessConfig[], selected: string, defaultWord: string): HarnessWord[] {
  const sel = configs.find((c) => c.id === selected) ?? configs[0]
  if (!sel) return []
  const many = configs.length > 1
  const named = (c: HarnessConfig, what: string) => (many ? `${what} · ${c.name}` : what)
  const order = [sel, ...configs.filter((c) => c !== sel)]
  const slugs = configs.map((c) => slug(c.name))
  const configWord = (c: HarnessConfig) => {
    const i = configs.indexOf(c)
    const own = slugs[i] ?? ""
    return slugs.filter((s) => s === own).length > 1 ? `${own}-${i + 1}` : own
  }
  const out: HarnessWord[] = []
  const add = (word: string, harness: Harness, label: string) => {
    if (!out.some((x) => x.word.toLowerCase() === word.toLowerCase())) out.push({ word, harness, label })
  }
  add(defaultWord, { config: sel.id, model: "" }, named(sel, "Default model"))
  for (const c of order) for (const m of modelWords(c)) add(m.word, { config: c.id, model: m.id }, named(c, m.label))
  if (many) {
    for (const c of order) {
      for (const m of modelWords(c)) {
        if (configs.some((o) => o !== c && (o.agent === c.agent || o.models.some((x) => x.id.toLowerCase() === m.id.toLowerCase())))) {
          add(`${m.word}.${configWord(c)}`, { config: c.id, model: m.id }, named(c, m.label))
        }
      }
    }
    for (const c of order) add(configWord(c), { config: c.id, model: "" }, named(c, "Default model"))
  }
  return out
}

export function harnessesOf(words: HarnessWord[], given: string[]): Harness[] {
  const out: Harness[] = []
  for (const g of given) {
    const w = words.find((x) => x.word.toLowerCase() === g.toLowerCase())
    if (w && !out.some((h) => h.config === w.harness.config && h.model === w.harness.model)) out.push(w.harness)
  }
  return out
}

export const sameHarness = (a: Harness | undefined, b: Harness) => !!a && a.config === b.config && a.model === b.model

export const newFanoutId = () =>
  `${nowMillis().toString(36)}-${Array.from(crypto.getRandomValues(new Uint32Array(2)), (n) => n.toString(36))
    .join("")
    .slice(0, 8)}`
