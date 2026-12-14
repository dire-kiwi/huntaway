export interface McpRunSettings {
  readonly cwd: string
  readonly github_account: string | null
  readonly review: boolean
  readonly in_process: boolean
  readonly desktop: boolean
  readonly spaces?: boolean | undefined
  readonly browser?: boolean | undefined
  readonly learning?: boolean | undefined
  /** HE-164: an assistant or routine thread's run: the board's server offers the assistant-only tools (written only when it is). */
  readonly assistant?: boolean | undefined
  /** HE-164: the assistant's run was launched with the dedicated `settings` MCP server (written only when it was). */
  readonly settings?: boolean | undefined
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
