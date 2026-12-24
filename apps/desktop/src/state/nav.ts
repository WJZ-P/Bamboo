import { createContext, useContext } from "react";

export type PageId = "overview" | "console" | "players" | "plugins" | "settings";

export const PAGES: readonly { id: PageId; label: string }[] = [
  { id: "overview", label: "总览" },
  { id: "console", label: "控制台" },
  { id: "players", label: "玩家" },
  { id: "plugins", label: "插件" },
  { id: "settings", label: "设置" },
];

interface Nav {
  page: PageId;
  go: (page: PageId) => void;
}

export const NavContext = createContext<Nav>({ page: "overview", go: () => {} });

export const useNav = () => useContext(NavContext);
