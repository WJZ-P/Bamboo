import { useEffect, useMemo } from "react";

import { plugins, rosters } from "../../state/lists";
import { players } from "../../state/players";
import { createStore } from "../../state/store";
import { world } from "../../state/world";
import { type Known, type Read, reader, type Tree } from "./grammar";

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

const NONE: readonly never[] = [];

/** 读一行命令要的全部东西。还没取到时 `read` 是空的。 */
export function useKnown(): { read: Read | null; known: Known } {
  useEffect(() => void fetchGrammar(), []);
  const loaded = grammar.use((value) => value);
  const people = players.use((view) => view.list);
  const lists = rosters.useAnswer().value;
  const installed = plugins.useAnswer().value;
  const borders = world.use((view) => view.info?.borders);
  const known = useMemo((): Known => ({
    online: people.map(({ name }) => name),
    banned: lists?.bans.map(({ name }) => name) ?? NONE,
    operators: lists?.operators.map(({ name }) => name) ?? NONE,
    whitelisted: lists?.whitelist.map(({ name }) => name) ?? NONE,
    dimensions: borders?.map(({ dim }) => dim) ?? ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"],
    plugins: new Map(
      installed?.running
        ? installed.plugins.filter(({ state }) => state === "enabled").flatMap(({ id, name, commands }) =>
            commands.flatMap((command): [string, string][] => [[`${id}:${command}`, name || id], [command, name || id]]))
        : [],
    ),
    names: loaded?.names ?? {},
  }), [people, lists, installed, borders, loaded]);
  return { read: loaded?.read ?? null, known };
}
