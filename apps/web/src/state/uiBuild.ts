import { Effect, Layer } from "effect"
import { FetchHttpClient, HttpClient, HttpClientResponse } from "effect/http"
import { Atom } from "effect/reactivity"

export const entryScripts = (doc: Document): string =>
  [...doc.querySelectorAll<HTMLScriptElement>("script[type=module][src]")].map((s) => s.getAttribute("src")).join(" ")

export const loadedUiBuild: string = entryScripts(document)

const pageRuntime = Atom.runtime(Layer.merge(FetchHttpClient.layer, Layer.succeed(FetchHttpClient.RequestInit, { cache: "no-store" })))

export const servedUiBuildAtom = pageRuntime.atom(
  HttpClient.get("/").pipe(
    Effect.flatMap(HttpClientResponse.filterStatusOk),
    Effect.flatMap((res) => res.text),
    Effect.map((html) => entryScripts(new DOMParser().parseFromString(html, "text/html"))),
    Effect.orElseSucceed(() => ""),
  ),
)
