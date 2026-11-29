import { Option, Predicate, Schema } from "effect"

// Where a language server works is the host's to say, not its client's (HE-137): a client's `initialize` request is
// given the repository as its root, the repository and the thread's folder as its workspace folders, and the board's
// options for the server, before the server reads it. A client that names no root (Monaco's own does) still gets a
// server that knows its project, and one that names another gets this one. Pure.

/** Where a language server works: its root, the folders of its workspace, and its `initializationOptions`. */
export interface Roots {
  /** The repository's path, and its `file://` address. */
  readonly repo: string
  readonly repoUri: string
  /** The thread's folder's address. */
  readonly workUri: string
  readonly options: unknown
}

const Json = Schema.fromJsonString(Schema.Unknown)
const decode = Schema.decodeOption(Json)
const encode = Schema.encodeOption(Json)

const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)

/** A client's message with `roots` written into it when it's the `initialize` request; any other, and one that isn't JSON, as it is. */
export const rooted = (message: string, roots: Roots): string => {
  // Cheap for every other message: the request's method is near its start.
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
      ...(roots.options === null || roots.options === undefined ? {} : { initializationOptions: roots.options }),
    },
  }
  return Option.getOrElse(encode(filled), () => message)
}
