// HE-137: Monaco for a guide's editors (docs/plan/16-learning.md, "Editors and files"). A chunk of its own, loaded when
// a guide's first editor is shown: the editor, its features and every language's colours, without the language
// services Monaco ships (its TypeScript one answers from the open file alone; a guide's editors ask the host's own
// language servers, `lsp.ts`).
import { editor, Uri, type IPosition, type IRange } from "monaco-editor/editor"
import "monaco-editor/features/register.all"
import "monaco-editor/languages/definitions/register.all"

globalThis.MonacoEnvironment = { getWorker: () => new Worker(new URL("./monaco.worker.ts", import.meta.url), { type: "module" }) }

export { editor, Uri }

/** A language as Monaco names it, from the protocol's name for it (`languageOf`): the two differ for the React dialects and the shell. */
export const monacoLanguage = (language: string | null): string =>
  language === "typescriptreact"
    ? "typescript"
    : language === "javascriptreact"
      ? "javascript"
      : language === "shellscript"
        ? "shell"
        : (language ?? "plaintext")

const THEME = "huntaway"

/** One of index.css's colours as it is now (the profile's tint changes them), or `stock` when it isn't a plain hex. */
const colour = (name: string, stock: string): string => {
  const value = getComputedStyle(document.documentElement).getPropertyValue(`--color-${name}`).trim()
  return /^#[0-9a-f]{6}$/i.test(value) ? value : stock
}

/** Monaco in the board's colours, as they are now. */
export function applyTheme(): void {
  const bg = colour("bg", "#0b0b0e")
  const panel = colour("panel-2", "#16161d")
  const line = colour("line-strong", "#33333f")
  const accent = colour("accent", "#7c7cf8")
  editor.defineTheme(THEME, {
    base: "vs-dark",
    inherit: true,
    rules: [],
    colors: {
      "editor.background": bg,
      "editor.foreground": colour("fg", "#e6e6ec"),
      "editorGutter.background": bg,
      "editorLineNumber.foreground": colour("faint", "#6b6b7b"),
      "editorLineNumber.activeForeground": colour("muted", "#9a9aab"),
      "editor.lineHighlightBackground": "#ffffff08",
      "editor.lineHighlightBorder": "#00000000",
      "editorCursor.foreground": accent,
      "editor.selectionBackground": `${accent}55`,
      "editor.inactiveSelectionBackground": `${accent}33`,
      "editorWidget.background": panel,
      "editorWidget.border": line,
      "editorHoverWidget.background": panel,
      "editorHoverWidget.border": line,
      "editorSuggestWidget.background": panel,
      "editorSuggestWidget.border": line,
      "editorSuggestWidget.selectedBackground": `${accent}33`,
      "editorIndentGuide.background1": colour("line", "#24242e"),
      "scrollbarSlider.background": "#ffffff14",
      "scrollbarSlider.hoverBackground": "#ffffff22",
      "scrollbarSlider.activeBackground": "#ffffff33",
      focusBorder: "#00000000",
    },
  })
  editor.setTheme(THEME)
}

/** A file's model: the one there is for its address, else a new one with `content`. */
export function modelFor(file: { readonly uri: string; readonly content: string; readonly language: string | null }): editor.ITextModel {
  const uri = Uri.parse(file.uri)
  return editor.getModel(uri) ?? editor.createModel(file.content, monacoLanguage(file.language), uri)
}

/** What an editor does when a definition, a reference or a link leads to another file: whether it showed it. */
export type Opener = (file: Uri, at: IRange | IPosition | undefined) => boolean

const openers = new Map<editor.ICodeEditor, Opener>()

editor.registerEditorOpener({ openCodeEditor: (source, resource, at) => openers.get(source)?.(resource, at) ?? false })

/** Has `opener` show the other files `from` is led to; the returned function takes it back. */
export function onOpen(from: editor.ICodeEditor, opener: Opener): () => void {
  openers.set(from, opener)
  return () => {
    if (openers.get(from) === opener) openers.delete(from)
  }
}

/** The line a place starts on, from 1. */
export const lineOf = (at: IRange | IPosition | undefined): number | null =>
  at === undefined ? null : "startLineNumber" in at ? at.startLineNumber : at.lineNumber
