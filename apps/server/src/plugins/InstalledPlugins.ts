import { Context, Layer } from "effect"
import type { Plugin } from "@huntaway/plugin"

export interface InstalledPluginsShape {
  readonly plugins: ReadonlyArray<Plugin>
}

export class InstalledPlugins extends Context.Service<InstalledPlugins, InstalledPluginsShape>()("huntaway-server/plugins/InstalledPlugins") {
  static readonly layer = (plugins: ReadonlyArray<Plugin>) => Layer.succeed(InstalledPlugins, InstalledPlugins.of({ plugins }))
}
