import { LANGUAGE_SERVERS } from "@huntaway/contracts"
import type { LanguageServerId } from "@huntaway/contracts"

export interface Candidate {
  readonly command: string
  readonly args: ReadonlyArray<string>
  readonly local?: boolean
  readonly typescript7?: boolean
}

export interface ServerSpec {
  readonly id: LanguageServerId
  readonly name: string
  readonly languages: ReadonlyArray<string>
  readonly candidates: ReadonlyArray<Candidate>
  readonly install: string
  readonly options?: (dirs: { readonly repo: string; readonly work: string }) => unknown
}

const HOW: { readonly [Id in LanguageServerId]: Pick<ServerSpec, "candidates" | "install" | "options"> } = {
  typescript: {
    candidates: [
      { command: "tsc", args: ["--lsp", "--stdio"], local: true, typescript7: true },
      { command: "typescript-language-server", args: ["--stdio"], local: true },
      { command: "tsgo", args: ["--lsp", "--stdio"], local: true },
      { command: "vtsls", args: ["--stdio"], local: true },
    ],
    install: "typescript 7 or later in the project (its tsc is one), or typescript-language-server (npm install -g typescript-language-server typescript)",
  },
  rust: {
    candidates: [{ command: "rust-analyzer", args: [] }],
    install: "rust-analyzer (rustup component add rust-analyzer)",
    options: (dirs) => ({ cargo: { targetDir: `${dirs.work}/.lsp/rust-target` } }),
  },
  go: { candidates: [{ command: "gopls", args: [] }], install: "gopls (go install golang.org/x/tools/gopls@latest)" },
  python: {
    candidates: [
      { command: "basedpyright-langserver", args: ["--stdio"] },
      { command: "pyright-langserver", args: ["--stdio"] },
      { command: "pylsp", args: [] },
    ],
    install: "pyright (npm install -g pyright) or python-lsp-server",
  },
  clangd: { candidates: [{ command: "clangd", args: [] }], install: "clangd" },
}

export const SERVERS: ReadonlyArray<ServerSpec> = LANGUAGE_SERVERS.map((s) => Object.assign({}, s, HOW[s.id]))
export const serverFor = (language: string): ServerSpec | null => SERVERS.find((s) => s.languages.includes(language)) ?? null
export const majorOf = (packageJson: string): number | null => {
  const version = /"version"\s*:\s*"(\d+)\./.exec(packageJson)?.[1]
  return version === undefined ? null : Number.parseInt(version, 10)
}
