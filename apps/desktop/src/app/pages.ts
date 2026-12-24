import type { ComponentType } from "react";

import ConsolePage from "../pages/console";
import HomePage from "../pages/home";
import PerfPage from "../pages/perf";
import PlayersPage from "../pages/players";
import PluginsPage from "../pages/plugins";
import SettingsPage from "../pages/settings";
import WorldPage from "../pages/world";
import type { PageId } from "./route";

export const VIEWS: Record<PageId, ComponentType> = {
  home: HomePage,
  players: PlayersPage,
  world: WorldPage,
  perf: PerfPage,
  console: ConsolePage,
  plugins: PluginsPage,
  settings: SettingsPage,
};
