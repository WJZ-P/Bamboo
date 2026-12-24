// 把官方报告里的命令树和几张名字表压成控制台补全用的两个小文件。换游戏版本时重新跑一次：
//
//   node scripts/command-tree.mjs
//
// 读仓库里已经导出的 target/vanilla/generated/reports/，写到 src/components/console/。Bamboo 没有的命令不要。
//
// Packs the official command tree and a few registries into two small files for the console's
// completion. Run it again for a new game version, once the vanilla reports are generated.
import { readFileSync, writeFileSync } from "node:fs";

const at = (path) => new URL(path, import.meta.url);
const REPORTS = "../../../target/vanilla/generated/reports/";
const read = (name) => JSON.parse(readFileSync(at(REPORTS + name), "utf8"));
const OUT = "../src/components/console/";

/** 开给局域网的那两条，专用服务器上没有。 / For opening a single-player world to the LAN. */
const ABSENT = new Set(["publish", "unpublish"]);

const report = read("commands.json");
/** 一样的子树只存一份。一个节点：`[名字, 参数类型的下标或 -1, 能不能执行, 孩子, 转到哪条命令]`，后面空的不写。 */
const nodes = [];
const kinds = [];
const known = new Map();
function keep(list, value) {
  const key = JSON.stringify(value);
  const map = known.get(list) ?? known.set(list, new Map()).get(list);
  if (!map.has(key)) map.set(key, list.push(value) - 1);
  return map.get(key);
}
function pack(name, node) {
  const { parser, properties = {}, executable, redirect } = node;
  const kind = parser
    ? keep(kinds, [parser.replace(/^(minecraft|brigadier):/, ""), ...(Object.keys(properties).length ? [properties] : [])])
    : -1;
  const children = Object.entries(node.children ?? {}).map(([child, inside]) => pack(child, inside));
  // `execute run` 和 `return run` 后面是任意一条命令，报告里什么都不写。 / Any command may follow these.
  const to = redirect?.[0] ?? (!children.length && !executable ? "*" : undefined);
  const packed = [name, kind, executable ? 1 : 0];
  if (children.length || to) packed.push(children);
  if (to) packed.push(to);
  return keep(nodes, packed);
}
const roots = Object.entries(report.children).filter(([name]) => !ABSENT.has(name)).map(([name, node]) => pack(name, node));
roots.push(pack("plugins", { executable: true, children: { "dev-restart": { executable: true } } }));
writeFileSync(at(`${OUT}tree.json`), `${JSON.stringify({ kinds, nodes, roots })}\n`);

const registries = read("registries.json");
const names = (registry, but = []) => {
  const skip = new Set(but);
  return Object.keys(registries[registry].entries).map((id) => id.replace(/^minecraft:/, "")).filter((id) => id !== "air" && !skip.has(id)).sort();
};
const items = names("minecraft:item");
const blocks = new Set(names("minecraft:block"));
const lists = {
  // 大多数方块也是物品：各存一份只在一边的。 / Most blocks are items too, so only the differences are kept.
  both: items.filter((id) => blocks.has(id)),
  item: items.filter((id) => !blocks.has(id)),
  block: names("minecraft:block", items),
  entity_type: names("minecraft:entity_type"),
  mob_effect: names("minecraft:mob_effect"),
  attribute: names("minecraft:attribute"),
  particle: names("minecraft:particle_type"),
};
writeFileSync(at(`${OUT}names.json`), `${JSON.stringify(Object.fromEntries(Object.entries(lists).map(([key, list]) => [key, list.join(" ")])))}\n`);
