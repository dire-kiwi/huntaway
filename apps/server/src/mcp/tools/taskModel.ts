import { Effect, Option, Result } from "effect"
import type { AgentConfigId, ProjectId, ProfileId } from "@huntaway/contracts"
import { isClaudeModel, isCodexAlias, isCodexModel, latestCodexModelForAlias } from "@huntaway/shared"
import { AcpQueries } from "../../agents/AcpQueries.ts"
import { CodexQueries } from "../../agents/CodexQueries.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { ToolError } from "../tool.ts"

export interface TaskModelTarget {
  readonly profile_id: ProfileId
  readonly project_id: ProjectId | null
  readonly caller_config_id: AgentConfigId | null
  readonly existing?: {
    readonly key: string
    readonly claude_config_id: AgentConfigId | null
    readonly model: string | null
    readonly canSwitchConfig: boolean
  }
}

export interface ResolvedTaskModel {
  readonly claude_config_id?: AgentConfigId
  readonly model?: string | null
}

const hasCustomApi = (cfg: AgentConfigRow): boolean => cfg.agent === "claude" && cfg.api_url !== null && cfg.api_url.trim() !== ""

const ordered = (configs: ReadonlyArray<AgentConfigRow>, preferred: ReadonlyArray<AgentConfigId | null>): ReadonlyArray<AgentConfigRow> => {
  const out: Array<AgentConfigRow> = []
  const seen = new Set<AgentConfigId>()
  for (const id of preferred) {
    if (id === null || seen.has(id)) continue
    const found = configs.find((c) => c.id === id)
    if (found !== undefined) {
      seen.add(found.id)
      out.push(found)
    }
  }
  for (const c of configs) {
    if (!seen.has(c.id)) out.push(c)
  }
  return out
}

const findOffered = (models: ReadonlyArray<{ readonly id: string }>, wanted: string): string | null => {
  const low = wanted.toLowerCase()
  return models.find((m) => m.id.toLowerCase() === low)?.id ?? null
}

const describeConfigs = (configs: ReadonlyArray<AgentConfigRow>): string =>
  configs.length === 0 ? "none" : configs.map((c) => `${c.name} (${c.agent}, ${c.id})`).join(", ")

const incompatibleFor = (cfg: AgentConfigRow, model: string): string | null => {
  if (cfg.agent === "codex" && isClaudeModel(model)) return `model "${model}" is a Claude model and can't run on Codex config "${cfg.name}"`
  if (cfg.agent === "claude" && !hasCustomApi(cfg) && (isCodexModel(model) || isCodexAlias(model)))
    return `model "${model}" is a Codex model and can't run on Claude config "${cfg.name}"`
  return null
}

const resolveExplicitConfig = (
  available: ReadonlyArray<AgentConfigRow>,
  ref: string,
  callerConfigId: AgentConfigId | null,
): Effect.Effect<AgentConfigRow, ToolError> => {
  const exact = available.find((c) => c.id === ref)
  if (exact !== undefined) return Effect.succeed(exact)
  const low = ref.toLowerCase()
  const byName = available.find((c) => c.name.toLowerCase() === low)
  if (byName !== undefined) return Effect.succeed(byName)
  if (low === "claude" || low === "codex" || low === "acp") {
    const byAgent = ordered(
      available.filter((c) => c.agent === low),
      [callerConfigId],
    )[0]
    if (byAgent !== undefined) return Effect.succeed(byAgent)
  }
  return Effect.fail(ToolError.other(`unknown agent config "${ref}" for this project/profile (available: ${describeConfigs(available)})`))
}

export const makeTaskModelResolver = Effect.gen(function* () {
  const tasks = yield* TaskRepo
  const configs = yield* AgentConfigRepo
  const codex = yield* CodexQueries
  const acp = yield* AcpQueries

  const loadConfigs = Effect.fnUntraced(function* (profileId: ProfileId, projectId: ProjectId | null): Effect.fn.Return<ReadonlyArray<AgentConfigRow>> {
    const project = projectId === null ? null : yield* tasks.project(projectId)
    const ids = yield* tasks.configs(profileId, project)
    const rows = yield* Effect.forEach(ids, (id) => configs.get(id), { concurrency: 1 })
    return rows.flatMap((r) => (Option.isSome(r) ? [r.value] : []))
  })

  const acpOffers = Effect.fnUntraced(function* (cfg: AgentConfigRow, wanted: string): Effect.fn.Return<string | null> {
    if (cfg.agent !== "acp") return null
    const list = yield* acp.models(cfg).pipe(Effect.orElseSucceed(() => []))
    return findOffered(list, wanted)
  })

  const codexOffers = Effect.fnUntraced(function* (cfg: AgentConfigRow, wanted: string): Effect.fn.Return<string | null> {
    if (cfg.agent !== "codex") return null
    const list = yield* codex.models(cfg).pipe(Effect.orElseSucceed(() => []))
    return findOffered(list, wanted)
  })

  const resolveCodexAliasOn = Effect.fnUntraced(function* (
    candidates: ReadonlyArray<AgentConfigRow>,
    alias: string,
  ): Effect.fn.Return<{ readonly cfg: AgentConfigRow; readonly model: string }, ToolError> {
    const seenIds: Array<string> = []
    let lastReason: string | null = null
    for (const cfg of candidates) {
      const res = yield* Effect.result(codex.models(cfg))
      if (Result.isSuccess(res)) {
        const matched = latestCodexModelForAlias(res.success, alias)
        if (matched !== undefined) return { cfg, model: matched.id }
        for (const m of res.success) if (!seenIds.includes(m.id)) seenIds.push(m.id)
      } else {
        lastReason = res.failure.reason
      }
    }
    if (seenIds.length > 0) return yield* ToolError.other(`no Codex model matches "${alias}" (available: ${seenIds.join(", ")})`)
    if (lastReason !== null)
      return yield* ToolError.other(`couldn't look up Codex models to resolve "${alias}" (${lastReason}); pass a full model id like gpt-6.3-astra`)
    return yield* ToolError.other(`no Codex model matches "${alias}"; pass a full model id like gpt-6.3-astra`)
  })

  const resolveModelForFixedConfig = Effect.fnUntraced(function* (
    cfg: AgentConfigRow,
    model: string,
    startedKey: string | null,
  ): Effect.fn.Return<string, ToolError> {
    const mismatch = incompatibleFor(cfg, model)
    if (mismatch !== null) {
      return yield* ToolError.other(
        startedKey === null ? mismatch : `can't set model "${model}" on ${startedKey}: its agent has already started on ${cfg.agent} ("${cfg.name}")`,
      )
    }
    if (cfg.agent === "codex" && isCodexAlias(model)) return (yield* resolveCodexAliasOn([cfg], model)).model
    if (cfg.agent === "acp") return (yield* acpOffers(cfg, model)) ?? model
    return model
  })

  const canKeepModelOnSwitch = Effect.fnUntraced(function* (from: AgentConfigRow | null, to: AgentConfigRow, model: string): Effect.fn.Return<boolean> {
    if (from !== null && from.agent === to.agent) {
      if (to.agent === "claude" && hasCustomApi(from) && !hasCustomApi(to)) return isClaudeModel(model)
      if (to.agent === "acp" && from.id !== to.id) {
        const list = yield* acp.models(to).pipe(Effect.orElseSucceed(() => []))
        return list.length > 0 ? findOffered(list, model) !== null : from.command === to.command
      }
      return incompatibleFor(to, model) === null
    }
    if (to.agent === "claude") return isClaudeModel(model) || hasCustomApi(to)
    if (to.agent === "codex") return isCodexModel(model) || isCodexAlias(model) || (yield* codexOffers(to, model)) !== null
    return (yield* acpOffers(to, model)) !== null
  })

  const resolve = Effect.fnUntraced(function* (
    target: TaskModelTarget,
    requestedConfig: string | undefined,
    requestedModel: string | undefined,
  ): Effect.fn.Return<ResolvedTaskModel, ToolError> {
    const rawConfig = requestedConfig === undefined ? undefined : requestedConfig.trim()
    const rawModel = requestedModel === undefined ? undefined : requestedModel.trim()
    if (rawConfig === undefined && rawModel === undefined) return {}
    if (rawConfig === undefined && rawModel === "") return { model: null }

    const available = yield* loadConfigs(target.profile_id, target.project_id)
    const existing = target.existing
    const canSwitch = existing === undefined ? true : existing.canSwitchConfig
    const resetToDefault = existing !== undefined && rawConfig === ""
    const currentConfig: AgentConfigRow | null =
      existing === undefined
        ? (available[0] ?? null)
        : existing.claude_config_id !== null
          ? (available.find((c) => c.id === existing.claude_config_id) ?? Option.getOrNull(yield* configs.get(existing.claude_config_id)))
          : (available[0] ?? null)

    const pickOut = (chosen: AgentConfigRow, model: string): ResolvedTaskModel =>
      existing === undefined || resetToDefault
        ? { claude_config_id: chosen.id, model }
        : { ...(chosen.id === existing.claude_config_id ? {} : { claude_config_id: chosen.id }), model }

    // Explicit agent config requested.
    if (rawConfig !== undefined) {
      if (existing !== undefined && !canSwitch) {
        return yield* ToolError.other(`can't change agent config on ${existing.key}: its agent has already started`)
      }
      if (rawConfig !== "") {
        const chosen = yield* resolveExplicitConfig(available, rawConfig, target.caller_config_id)
        if (rawModel !== undefined && rawModel !== "") {
          const model = yield* resolveModelForFixedConfig(chosen, rawModel, null)
          return { claude_config_id: chosen.id, model }
        }
        if (rawModel === "") return { claude_config_id: chosen.id, model: null }
        const keptModel = existing?.model?.trim() || null
        const dropOldModel = keptModel !== null && !(yield* canKeepModelOnSwitch(currentConfig, chosen, keptModel))
        return { claude_config_id: chosen.id, ...(dropOldModel ? { model: null } : {}) }
      }
      // Empty string resets config to default on update_task when no model is given.
      if (existing !== undefined && (rawModel === undefined || rawModel === "")) {
        const fallback = available[0]
        const keptModel = rawModel === "" ? null : existing.model?.trim() || null
        const dropOldModel = fallback !== undefined && keptModel !== null && !(yield* canKeepModelOnSwitch(currentConfig, fallback, keptModel))
        return {
          ...(fallback === undefined ? {} : { claude_config_id: fallback.id }),
          ...(rawModel === "" || dropOldModel ? { model: null } : {}),
        }
      }
    }

    if (rawModel === undefined || rawModel === "") return rawModel === "" ? { model: null } : {}
    const m = rawModel

    // Task already has a session / is running: keep its config and validate/resolve against it.
    if (existing !== undefined && !canSwitch) {
      if (currentConfig !== null) return { model: yield* resolveModelForFixedConfig(currentConfig, m, existing.key) }
      if (isCodexModel(m) || isCodexAlias(m)) {
        return yield* ToolError.other(`can't set Codex model "${m}" on ${existing.key}: this project/profile has no Codex config`)
      }
      return { model: m }
    }

    const baseConfig = resetToDefault ? (available[0] ?? null) : currentConfig
    const prefer: ReadonlyArray<AgentConfigId | null> = resetToDefault ? [baseConfig?.id ?? null] : [baseConfig?.id ?? null, target.caller_config_id]

    // 1. Codex short alias (astra, sol, terra, luna): resolve against Codex config's models.
    if (isCodexAlias(m)) {
      const codexConfigs = ordered(
        available.filter((c) => c.agent === "codex"),
        prefer,
      )
      if (codexConfigs.length === 0) return yield* ToolError.other(`model "${m}" requires a Codex agent config, but this project/profile has no Codex config`)
      const resolved = yield* resolveCodexAliasOn(codexConfigs, m)
      return pickOut(resolved.cfg, resolved.model)
    }

    // 2. Full Codex model id (gpt-*, codex*, o<digit>*).
    if (isCodexModel(m)) {
      if (baseConfig?.agent === "acp") {
        const offered = yield* acpOffers(baseConfig, m)
        if (offered !== null) return pickOut(baseConfig, offered)
      }
      const codexConfigs = ordered(
        available.filter((c) => c.agent === "codex"),
        prefer,
      )
      if (codexConfigs.length === 1 && codexConfigs[0] !== undefined) return pickOut(codexConfigs[0], m)
      if (codexConfigs.length > 1) {
        for (const cfg of codexConfigs) {
          const offered = yield* codexOffers(cfg, m)
          if (offered !== null) return pickOut(cfg, offered)
        }
        const first = codexConfigs[0]
        if (first !== undefined) return pickOut(first, m)
      }
      for (const cfg of ordered(
        available.filter((c) => c.agent === "acp"),
        prefer,
      )) {
        const offered = yield* acpOffers(cfg, m)
        if (offered !== null) return pickOut(cfg, offered)
      }
      if (baseConfig !== null && hasCustomApi(baseConfig)) return pickOut(baseConfig, m)
      return yield* ToolError.other(`model "${m}" requires a Codex agent config, but this project/profile has no Codex config`)
    }

    // 3. Claude alias or model id (fable, opus, sonnet, haiku, claude-*).
    if (isClaudeModel(m)) {
      if (available.length === 0) return { model: m }
      if (baseConfig?.agent === "acp") {
        const offered = yield* acpOffers(baseConfig, m)
        if (offered !== null) return pickOut(baseConfig, offered)
      }
      const claudeConfig = ordered(
        available.filter((c) => c.agent === "claude"),
        prefer,
      )[0]
      if (claudeConfig !== undefined) return pickOut(claudeConfig, m)
      for (const cfg of ordered(
        available.filter((c) => c.agent === "acp"),
        prefer,
      )) {
        const offered = yield* acpOffers(cfg, m)
        if (offered !== null) return pickOut(cfg, offered)
      }
      return yield* ToolError.other(`model "${m}" requires a Claude agent config, but this project/profile has no Claude config`)
    }

    // 4. Other model id (e.g. ACP / Gemini model or custom model): match against non-Claude configs that offer it.
    for (const cfg of ordered(
      available.filter((c) => c.agent !== "claude"),
      prefer,
    )) {
      const offered = cfg.agent === "codex" ? yield* codexOffers(cfg, m) : yield* acpOffers(cfg, m)
      if (offered !== null) return pickOut(cfg, offered)
    }
    return resetToDefault && baseConfig !== null ? pickOut(baseConfig, m) : { model: m }
  })

  return { resolve, loadConfigs }
})
