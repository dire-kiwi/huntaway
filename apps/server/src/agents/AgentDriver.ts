export interface McpRunSettings {
  readonly cwd: string
  readonly github_account: string | null
  readonly review: boolean
  readonly in_process: boolean
  readonly desktop: boolean
  readonly spaces?: boolean | undefined
  readonly browser?: boolean | undefined
  readonly learning?: boolean | undefined
}

export interface ProcessSpec {
  readonly program: string
  readonly args: ReadonlyArray<string>
  readonly env: ReadonlyArray<readonly [string, string]>
  readonly cwd: string
}

export interface LaunchSpec extends ProcessSpec {
  readonly configDir: string | null
  readonly prompt: string
  readonly input: boolean
  readonly promptId: string | null
  readonly systemPrompt: string | null
  readonly mcpServers: Readonly<Record<string, unknown>> | null
  readonly mcpRun: McpRunSettings | null
  readonly codex?: unknown
  readonly acp?: unknown
}
