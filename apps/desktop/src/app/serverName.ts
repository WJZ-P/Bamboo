import { settings } from "../state/settings";

const FACTORY = "A Minecraft Server";

/** 服务器叫什么：介绍的第一行，去掉颜色代码。没改过的那句英文不算名字。 / The first line of the description. */
export function serverName(motd: string | undefined) {
  const line = (motd ?? "").replace(/§./g, "").split(/\n|\\n/)[0].trim();
  return !line || line === FACTORY ? "Bamboo" : line;
}
export const useServerName = () => serverName(settings.use((view) => view.saved?.motd));
