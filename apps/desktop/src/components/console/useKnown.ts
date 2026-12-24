import { useEffect, useMemo, useState } from "react";

import { getRosters, listPlugins, type Rosters } from "../../api";
import { useServer } from "../../state/ServerContext";
import { createStore } from "../../state/store";
import { world } from "../../state/world";
import { type Known, type Read, reader, type Tree } from "./grammar";
import { pluginCommands } from "./pluginCommands";

/** 命令树和名字表有几十 KB，打开控制台以后才去取。 / The command tree is fetched once the console opens. */
const grammar = createStore<{ read: Read; names: Known["names"] } | null>(null);
let asked = false;
async function fetchGrammar() {
  if (asked) return;
  asked = true;
  try {
    const [{ default: tree }, { default: packed }] = await Promise.all([import("./tree.json"), import("./names.json")]);
    const { both, item, block, ...others } = Object.fromEntries(Object.entries(packed).map(([key, list]) => [key, list.split(" ")]));
    grammar.set({ read: reader(tree as unknown as Tree), names: { ...others, item: [...both, ...item].sort(), block: [...both, ...block].sort() } });
  } catch {
    // 没取到就没有补全，命令照样能发；下次打开再试。 / Without it commands still work.
    asked = false;
  }
}

const DIMENSIONS = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"];
const PLUGINS_MS = 5000;

/** 读一行命令要的全部东西，正在打字时才去问插件和名单。`read` 是空的就是命令树还没取到。 */
export function useKnown(typing: boolean, text: string): { read: Read | null; known: Known } {
  useEffect(() => void fetchGrammar(), []);
  const { snapshot } = useServer();
  const loaded = grammar.use((value) => value);
  const borders = world.use((view) => view.info?.borders);
  const [plugins, setPlugins] = useState<Known["plugins"]>(() => new Map());
  const [rosters, setRosters] = useState<Rosters | null>(null);

  const startedAtMs = snapshot?.startedAtMs;
  useEffect(() => {
    if (!typing) return;
    let left = false;
    // 出错停掉的插件、开发重启换过的命令，隔一会儿就跟上。没问到就先只补游戏自己的命令。
    const ask = () => void listPlugins().then((view) => { if (!left) setPlugins(pluginCommands(view)); }, () => {});
    ask();
    const timer = window.setInterval(ask, PLUGINS_MS);
    return () => {
      left = true;
      window.clearInterval(timer);
    };
  }, [typing, startedAtMs]);

  // 解封、移出名单、收回管理员时，提的是名单上的人。 / These complete people who are on a list.
  const lists = typing && /^\/?(pardon|deop|whitelist remove)\b/.test(text);
  useEffect(() => {
    if (!lists) return;
    let left = false;
    getRosters().then((next) => { if (!left) setRosters(next); }, () => {});
    return () => {
      left = true;
    };
  }, [lists]);

  const people = snapshot?.players;
  const known = useMemo((): Known => {
    const names = (list: "bans" | "operators" | "whitelist") => rosters?.[list].map(({ name }) => name) ?? [];
    return {
      online: people?.map(({ name }) => name) ?? [],
      banned: names("bans"),
      operators: names("operators"),
      whitelisted: names("whitelist"),
      dimensions: borders?.map(({ dim }) => dim) ?? DIMENSIONS,
      plugins,
      names: loaded?.names ?? {},
    };
  }, [people, rosters, borders, plugins, loaded]);
  return { read: loaded?.read ?? null, known };
}
