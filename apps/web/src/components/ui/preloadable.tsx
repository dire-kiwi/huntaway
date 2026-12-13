import { lazy, useState, type ComponentType } from "react"

export function preloadable<P extends object>(load: () => Promise<ComponentType<P>>) {
  let loaded: ComponentType<P> | null = null
  let loading: Promise<ComponentType<P>> | null = null
  const preload = () =>
    (loading ??= load().then(
      (c) => (loaded = c),
      (e) => {
        loading = null
        throw e
      },
    ))
  const Lazy = lazy(() => preload().then((c) => ({ default: c })))
  function Preloadable(props: P) {
    const [C] = useState<ComponentType<P>>(() => loaded ?? Lazy)
    return <C {...props} />
  }
  return Object.assign(Preloadable, { preload: () => void preload().catch(() => {}) })
}
