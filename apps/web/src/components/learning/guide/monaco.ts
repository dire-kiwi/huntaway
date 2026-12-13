import { editor, Uri, type IPosition, type IRange } from "monaco-editor/editor"
import "monaco-editor/features/register.all"
import "monaco-editor/languages/definitions/register.all"

globalThis.MonacoEnvironment = { getWorker: () => new Worker(new URL("./monaco.worker.ts", import.meta.url), { type: "module" }) }

export { editor, Uri, type IPosition, type IRange }
