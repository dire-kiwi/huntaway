export const CODEX_MODEL_ALIASES: ReadonlyArray<string> = ["sol", "astra", "terra", "luna"]

export const isClaudeModel = (model: string): boolean => {
  const m = model.trim().toLowerCase()
  return ["fable", "opus", "sonnet", "haiku", "default", "opusplan"].includes(m) || m.startsWith("claude")
}

export const isCodexModel = (model: string): boolean => /^(gpt-|codex|o\d)/iu.test(model.trim())

export const isCodexAlias = (model: string): boolean => CODEX_MODEL_ALIASES.includes(model.trim().toLowerCase())

export const latestCodexModelForAlias = <M extends { readonly id: string }>(models: ReadonlyArray<M>, alias: string): M | undefined => {
  const suffix = alias.trim().toLowerCase()
  if (!isCodexAlias(suffix)) return undefined
  const pattern = new RegExp(`^gpt-\\d+(?:\\.\\d+)*-${suffix}$`, "i")
  return models.filter((m) => pattern.test(m.id)).toSorted((a, b) => b.id.localeCompare(a.id, "en", { numeric: true }))[0]
}
