import type { AgentConfig } from "@huntaway/contracts"
import { expandHome } from "./adapterSupport.ts"

export const configDir = (config: Pick<AgentConfig, "config_dir" | "agent">, home: string): string => {
  const d = config.config_dir.trim()
  return expandHome(d === "" ? (config.agent === "codex" ? "~/.codex" : config.agent === "acp" ? "~/.gemini" : "~/.claude") : d, home)
}

export const acpHomeEnv = (config: Pick<AgentConfig, "config_dir" | "agent">, home: string): Record<string, string> =>
  config.agent !== "acp" || config.config_dir.trim() === "" ? {} : { GEMINI_HOME: configDir(config, home) }

export const apiEnv = (config: Pick<AgentConfig, "api_url" | "agent">, apiKey: string | null): ReadonlyArray<readonly [string, string]> =>
  config.api_url === null || config.agent !== "claude" || config.api_url.trim() === ""
    ? []
    : [
        ["ANTHROPIC_BASE_URL", config.api_url.trim().replace(/\/+$/, "")],
        ["ANTHROPIC_AUTH_TOKEN", apiKey ?? ""],
        ["ANTHROPIC_API_KEY", ""],
      ]

export const claudeCallEnv = (config: Pick<AgentConfig, "config_dir" | "agent" | "api_url">, apiKey: string | null, home: string): Record<string, string> =>
  Object.fromEntries([["CLAUDE_CONFIG_DIR", configDir(config, home)], ...apiEnv(config, apiKey)])
