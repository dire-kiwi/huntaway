export interface Semver {
  readonly major: number
  readonly minor: number
  readonly patch: number
  readonly pre: ReadonlyArray<string>
  readonly build: string
}

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/

export const parseVersion = (v: string): Semver | null => {
  const m = SEMVER.exec(v)
  return m === null ? null : { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3]), pre: m[4]?.split(".") ?? [], build: m[5] ?? "" }
}

export const parseLoose = (v: string): Semver | null => parseVersion(v.trim().replace(/^v+/, ""))

const comparePre = (a: ReadonlyArray<string>, b: ReadonlyArray<string>): number => {
  if ((a.length === 0) !== (b.length === 0)) return a.length === 0 ? 1 : -1
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const [x, y] = [a[i], b[i]]
    if (x === undefined) return -1
    if (y === undefined) return 1
    const [nx, ny] = [/^\d+$/.test(x), /^\d+$/.test(y)]
    if (nx && ny && Number(x) !== Number(y)) return Number(x) - Number(y)
    if (nx !== ny) return nx ? -1 : 1
    if (x !== y) return x < y ? -1 : 1
  }
  return 0
}

export const compare = (a: Semver, b: Semver): number =>
  a.major - b.major || a.minor - b.minor || a.patch - b.patch || comparePre(a.pre, b.pre) || (a.build === b.build ? 0 : a.build < b.build ? -1 : 1)

export const versionString = (v: Semver) =>
  `${v.major}.${v.minor}.${v.patch}${v.pre.length > 0 ? `-${v.pre.join(".")}` : ""}${v.build === "" ? "" : `+${v.build}`}`

const cmpStr = (v: string | null, than: Semver) => {
  const p = v === null ? null : parseVersion(v)
  return p === null ? null : compare(p, than)
}
export const sameVersion = (a: string, b: Semver) => cmpStr(a, b) === 0
export const newerThan = (v: string | null, than: Semver) => (cmpStr(v, than) ?? -1) > 0
export const olderThan = (v: string | null, than: Semver) => (cmpStr(v, than) ?? 1) < 0
