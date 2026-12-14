import { Option, Predicate, Schema } from "effect"

export interface Roots {
  readonly repo: string
  readonly repoUri: string
  readonly workUri: string
  readonly options: unknown
}

const Json = Schema.fromJsonString(Schema.Unknown)
const decode = Schema.decodeOption(Json)
const encode = Schema.encodeOption(Json)
const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)

export const rooted = (message: string, roots: Roots): string => {
  if (!message.includes('"initialize"')) return message
  const parsed = Option.getOrUndefined(decode(message))
  if (!isRecord(parsed) || parsed["method"] !== "initialize") return message
  const params = isRecord(parsed["params"]) ? parsed["params"] : {}
  const filled = {
    ...parsed,
    params: {
      ...params,
      rootUri: roots.repoUri,
      rootPath: roots.repo,
      workspaceFolders: [
        { uri: roots.repoUri, name: "repository" },
        { uri: roots.workUri, name: "folder" },
      ],
      ...(roots.options == null ? {} : { initializationOptions: roots.options }),
    },
  }
  return Option.getOrElse(encode(filled), () => message)
}
