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

// A file's model is one for its address, and outlives the editors on it: a guide's pages, and the tabs beside it,
// come and go while it stays. So what it says has two sources, told apart here: the file as an editor last read it
// (`modelRead`, `putBack`), and what the user typed since, which is theirs until it's kept (`wasTyped`, `wasKept`).

/** The models whose text was typed in and isn't known to be kept yet, by their addresses. */
const waiting = new Set<string>()
/** Whether a model's text is being set to what was read, which is no typing. */
const now = { reading: false }

const put = (model: editor.ITextModel, content: string): void => {
  now.reading = true
  try {
    model.setValue(content)
  } finally {
    now.reading = false
  }
}

/** A file's model: the one there is for its address, else a new one with `content`. */
export function modelFor(file: { readonly uri: string; readonly content: string; readonly language: string | null }): editor.ITextModel {
  const uri = Uri.parse(file.uri)
  const found = editor.getModel(uri)
  if (found !== null) return found
  const made = editor.createModel(file.content, monacoLanguage(file.language), uri)
  made.onWillDispose(() => waiting.delete(uri.toString()))
  return made
}

/**
 * A file's model for an editor that has just read the file. One that was there already is given the text read (the
 * file may have changed on disk since: its agent corrected it, a branch was checked out), unless something typed in it
 * still waits to be kept: then its text is the newer, and `waits` says so, for the editor to keep it.
 */
export function modelRead(file: { readonly uri: string; readonly content: string; readonly language: string | null }): {
  readonly model: editor.ITextModel
  readonly waits: boolean
} {
  const model = modelFor(file)
  const waits = waiting.has(model.uri.toString())
  if (!waits && model.getValue() !== file.content) put(model, file.content)
  return { model, waits }
}

/** A change to a model's text was the user's typing (not a file's text being put in it): it waits to be kept from now. */
export function wasTyped(model: editor.ITextModel): boolean {
  if (now.reading) return false
  waiting.add(model.uri.toString())
  return true
}

/** A model's text as it was at `version` is kept: nothing waits, unless more was typed since. */
export function wasKept(model: editor.ITextModel, version: number): void {
  if (model.isDisposed() || model.getVersionId() === version) waiting.delete(model.uri.toString())
}

/** Gives a model the file's own text (the user's copy was dropped): nothing of theirs waits. */
export function putBack(model: editor.ITextModel, content: string): void {
  put(model, content)
  waiting.delete(model.uri.toString())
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
