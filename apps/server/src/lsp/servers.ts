// The language servers the board knows how to run (HE-137, docs/plan/16-learning.md, "Language servers"): for a
// language, the programs to look for on the host, in order, and what to say when none is there. Pure: finding one is
// `LanguageServers`'.

/** A program that is a language server, as it's looked for. */
export interface Candidate {
  readonly command: string
  readonly args: ReadonlyArray<string>
  /** It may be the repository's own: `node_modules/.bin/<command>` there is tried before the host's PATH. */
  readonly local?: boolean
  /** Only the repository's own, and only when its `typescript` package is version 7 or later (whose `tsc` is a language server). */
  readonly typescript7?: boolean
}

export interface ServerSpec {
  /** `typescript`: what a client keys its connection on. */
  readonly id: string
  /** As shown: "TypeScript". */
  readonly name: string
  /** The languages it serves, as the protocol names them. */
  readonly languages: ReadonlyArray<string>
  readonly candidates: ReadonlyArray<Candidate>
  /** What to install for it, said when no candidate is found. */
  readonly install: string
  /** Its `initializationOptions`, given the folders it works in. */
  readonly options?: (dirs: { readonly repo: string; readonly work: string }) => unknown
}

export const SERVERS: ReadonlyArray<ServerSpec> = [
  {
    id: "typescript",
    name: "TypeScript",
    languages: ["typescript", "typescriptreact", "javascript", "javascriptreact"],
    candidates: [
      { command: "tsc", args: ["--lsp", "--stdio"], local: true, typescript7: true },
      { command: "typescript-language-server", args: ["--stdio"], local: true },
      { command: "tsgo", args: ["--lsp", "--stdio"], local: true },
      { command: "vtsls", args: ["--stdio"], local: true },
    ],
    install: "typescript 7 or later in the project (its tsc is one), or typescript-language-server (npm install -g typescript-language-server typescript)",
  },
  {
    id: "rust",
    name: "rust-analyzer",
    languages: ["rust"],
    candidates: [{ command: "rust-analyzer", args: [] }],
    install: "rust-analyzer (rustup component add rust-analyzer)",
    // Its checks build into a folder of the thread's own: the repository is read, never written.
    options: (dirs) => ({ cargo: { targetDir: `${dirs.work}/.lsp/rust-target` } }),
  },
  {
    id: "go",
    name: "gopls",
    languages: ["go"],
    candidates: [{ command: "gopls", args: [] }],
    install: "gopls (go install golang.org/x/tools/gopls@latest)",
  },
  {
    id: "python",
    name: "Pyright",
    languages: ["python"],
    candidates: [
      { command: "basedpyright-langserver", args: ["--stdio"] },
      { command: "pyright-langserver", args: ["--stdio"] },
      { command: "pylsp", args: [] },
    ],
    install: "pyright (npm install -g pyright) or python-lsp-server",
  },
  {
    id: "clangd",
    name: "clangd",
    languages: ["c", "cpp"],
    candidates: [{ command: "clangd", args: [] }],
    install: "clangd",
  },
]

/** The server for a language; null when the board knows none. */
export const serverFor = (language: string): ServerSpec | null => SERVERS.find((s) => s.languages.includes(language)) ?? null

/** A package's major version from its `package.json` text; null when it can't be read. */
export const majorOf = (packageJson: string): number | null => {
  const version = /"version"\s*:\s*"(\d+)\./.exec(packageJson)?.[1]
  return version === undefined ? null : Number.parseInt(version, 10)
}
