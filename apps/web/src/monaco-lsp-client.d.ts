// HE-137: Monaco's own client for language servers (`monaco-editor`'s `lsp` namespace), imported by itself: the
// package's main entry, which has it, loads every language and its workers too. vite.config.ts resolves the name.
declare module "monaco-lsp-client" {
  import type { lsp } from "monaco-editor"
  export const MonacoLspClient: typeof lsp.MonacoLspClient
  export type MonacoLspClientOptions = lsp.MonacoLspClientOptions
}
