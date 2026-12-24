import type { Text } from "../../api/text";
import { L, t } from "../../i18n/language.ts";
import { ARGUMENTS, HINTS, KINDS } from "./hints.ts";

/**
 * 照官方的命令树读一行命令：打到哪了、接下来能写什么、哪里写错了。只有算法，不碰界面，
 * `scripts/test-console-page.mjs` 单独测。树和名字表由 `scripts/command-tree.mjs` 导出。
 *
 * 只在拿得准的地方报错：没有这条命令、没有这个词、不是数、超出范围、后面多写了。背不下来的（组件、NBT、
 * 数据包里的名字）只看括号合没合上，由服务器说对不对。
 *
 * Reads a command line by the official command tree: where it is, what may follow and what is wrong.
 * It only objects where it can be sure; the rest is left for the server to judge.
 */
export interface Tree {
  kinds: readonly (readonly [name: string, properties?: Properties])[];
  /** `[名字, 参数类型的下标或 -1, 能不能执行, 孩子, 转到哪条命令]`，`*` 是任意一条。 */
  nodes: readonly Node[];
  roots: readonly number[];
}
interface Properties {
  type?: string;
  amount?: string;
  registry?: string;
  min?: number;
  max?: number;
}
type Node = readonly [name: string, kind: number, runs: number, children?: readonly number[], to?: string];

/** 补全和检查要知道的：谁在线、有哪些维度、游戏里有哪些名字。 */
export interface Known {
  online: readonly string[];
  /** 在名单上的，移出名单、解封时只提这些人。 */
  banned: readonly string[];
  operators: readonly string[];
  whitelisted: readonly string[];
  dimensions: readonly string[];
  /** 插件的命令 → 哪个插件。 */
  plugins: ReadonlyMap<string, string>;
  /** `item`、`block`、`entity_type` 这些。没取到时是空的，就不提也不查。 */
  names: Readonly<Record<string, readonly string[]>>;
}

export interface Option {
  /** 写成什么。 */
  text: string;
  /** 换掉这一行里从这到光标的一段。 */
  from: number;
  /** 后面还有要写的，填进去时多带一个空格。 */
  more: boolean;
  hint: string;
}

export interface Reading {
  /** 一段一段的颜色：命令里的词、填的东西、错的。 */
  parts: readonly { from: number; to: number; tone: "word" | "value" | "bad" }[];
  /** 正在写的这一项和后面的，第一个就是正在写的。 */
  usage: readonly string[];
  options: readonly Option[];
  /** 哪里开始错，为什么。 */
  error: { at: number; why: string } | null;
  /** 写到这里就能执行。 */
  ready: boolean;
}

const COLORS = "aqua black blue dark_aqua dark_blue dark_gray dark_green dark_purple dark_red gold gray green light_purple red reset white yellow".split(" ");
/** 就这么几种写法的参数。 / Arguments with a fixed set of values. */
const FIXED: Readonly<Record<string, readonly string[]>> = {
  gamemode: ["survival", "creative", "adventure", "spectator"],
  bool: ["true", "false"],
  entity_anchor: ["eyes", "feet"],
  team_color: COLORS,
  template_mirror: ["none", "front_back", "left_right"],
  template_rotation: ["none", "clockwise_90", "counterclockwise_90", "180"],
  heightmap: ["world_surface", "motion_blocking", "motion_blocking_no_leaves", "ocean_floor"],
};
/** 只提不查的。 / Offered, never enforced. */
const OFFERED: Readonly<Record<string, readonly string[]>> = {
  operation: ["=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"],
  swizzle: ["x", "y", "z", "xyz"],
  scoreboard_slot: ["list", "sidebar", "below_name"],
  time: ["1s", "10s", "1d"],
};
/** 按参数名认的：世界时钟上的几个时刻。 / Known by the argument's name: the marks on the world clock. */
const MARKS: Readonly<Record<string, readonly string[]>> = { timemarker: ["day", "noon", "night", "midnight"] };
/** 名字在哪张表里。 */
const LISTS: Readonly<Record<string, string>> = {
  item_stack: "item", item_predicate: "item", block_state: "block", block_predicate: "block", particle: "particle",
  "minecraft:entity_type": "entity_type", "minecraft:mob_effect": "mob_effect", "minecraft:attribute": "attribute",
};
const NUMBERS: Readonly<Record<string, number>> = { block_pos: 3, vec3: 3, vec2: 2, column_pos: 2, rotation: 2 };

const NO_COMMAND = (word: string) => L(`没有「${word}」这条命令`, `There is no command "${word}"`);
const NO_WORD = (word: string) => L(`这里不能写「${word}」`, `"${word}" does not fit here`);
const TOO_MUCH = L("后面多写了", "Nothing more fits here");
const NOT_NUMBER = (word: string) => L(`「${word}」不是数`, `"${word}" is not a number`);
const NOT_WHOLE = (word: string) => L(`「${word}」不是整数`, `"${word}" is not a whole number`);
const TOO_SMALL = (min: number) => L(`最小是 ${min}`, `It must be at least ${min}`);
const TOO_BIG = (max: number) => L(`最大是 ${max}`, `It must be at most ${max}`);
const UNKNOWN = (word: string) => L(`游戏里没有叫「${word}」的`, `The game has nothing called "${word}"`);
const ONLY_PLAYERS = L("这里只能选玩家", "Only players fit here");
const ONLY_ONE = L("这里只能选一个", "Only one fits here");
const NO_SELECTOR = (word: string) => L(`没有「${word}」这种选法`, `There is no selector "${word}"`);
const NOT_COORDINATE = (word: string) => L(`「${word}」不是坐标`, `"${word}" is not a coordinate`);

interface Taken {
  end: number;
  /** 错在哪、为什么。`open` 是还没写完，不算错。 */
  why?: Text;
  at?: number;
  open?: boolean;
}

/** 到下一个空格为止，引号和括号里的空格不算。 / To the next space outside quotes and brackets. */
function chunk(text: string, from: number): { end: number; open: boolean } {
  let depth = 0;
  let quote = "";
  let at = from;
  for (; at < text.length; at += 1) {
    const char = text[at];
    if (quote) {
      if (char === "\\") at += 1;
      else if (char === quote) quote = "";
    } else if (char === '"' || (char === "'" && depth > 0)) quote = char;
    else if (char === "[" || char === "{" || char === "(") depth += 1;
    else if (char === "]" || char === "}" || char === ")") depth -= 1;
    else if (char === " " && depth <= 0) break;
  }
  return { end: Math.min(at, text.length), open: depth > 0 || quote !== "" };
}

const bare = (id: string) => id.replace(/^minecraft:/, "");

/** 对得上吗：开头，或者 `_` `:` `.` `/` 后面，和游戏里一样。 / Matches at the start of any part, as in the game. */
export function fits(typed: string, name: string) {
  for (let at = name.indexOf(typed); at >= 0; at = name.indexOf(typed, at + 1)) {
    if (at === 0 || "_:./".includes(name[at - 1])) return true;
  }
  return false;
}

export function reader(tree: Tree) {
  const kindOf = (node: Node) => (node[1] < 0 ? null : tree.kinds[node[1]]);
  const childrenOf = (node: Node): readonly Node[] => (node[3] ?? []).map((index) => tree.nodes[index]);
  const roots = tree.roots.map((index) => tree.nodes[index]);
  const rootOf = new Map(roots.map((node) => [node[0], node]));
  /** 一条命令后面能接什么，转走的跟过去。 */
  const next = (node: Node): readonly Node[] => {
    const to = node[4];
    if (to === "*") return roots;
    const other = to && rootOf.get(to);
    return other ? next(other) : childrenOf(node);
  };

  function take(node: Node, text: string, from: number, known: Known): Taken {
    const kind = kindOf(node);
    if (!kind) {
      const end = chunk(text, from).end;
      return text.slice(from, end) === node[0] ? { end } : { end, why: NO_WORD(text.slice(from, end)) };
    }
    const [name, { type, amount, min = -Infinity, max = Infinity, registry } = {}] = kind;
    if (name === "message" || type === "greedy" || name === "component" || name === "style") return { end: text.length };
    const parts = NUMBERS[name];
    if (parts) {
      let end = from;
      for (let count = 0; count < parts; count += 1) {
        const start = count ? end + 1 : from;
        if (start > text.length || (count && text[end] !== " ")) return { end: text.length, open: true };
        end = chunk(text, start).end;
        const word = text.slice(start, end);
        if (!word) return { end: text.length, open: true };
        if (!/^(?:[~^]?-?\d*\.?\d+|[~^]-?|-)$/.test(word)) return { end, at: start, why: NOT_COORDINATE(word) };
      }
      return { end };
    }
    const { end, open } = chunk(text, from);
    const word = text.slice(from, end);
    if (open) return { end, open };
    if (name === "integer" || name === "float" || name === "double") {
      const value = Number(word);
      if (word === "-") return { end, open: true };
      if (!/^-?(?:\d+\.?\d*|\.\d+)$/.test(word)) return { end, why: NOT_NUMBER(word) };
      if (name === "integer" && !/^-?\d+$/.test(word)) return { end, why: NOT_WHOLE(word) };
      return value < min ? { end, why: TOO_SMALL(min) } : value > max ? { end, why: TOO_BIG(max) } : { end };
    }
    if (name === "time") return /^-?\d*\.?\d+[dst]?$/.test(word) ? { end } : { end, why: NOT_NUMBER(word) };
    if (FIXED[name]) return FIXED[name].includes(word) ? { end } : { end, why: NO_WORD(word) };
    if (name === "entity" && word[0] === "@") {
      const which = word[1] ?? "";
      if (!which) return { end, open: true };
      if (!"aeprsn".includes(which) || !/^@.(\[|$)/.test(word)) return { end, why: NO_SELECTOR(word.replace(/\[.*/, "")) };
      if (type === "players" && "en".includes(which) && !/type=/.test(word)) return { end, why: ONLY_PLAYERS };
      if (amount === "single" && "ae".includes(which) && !/limit=1\b/.test(word)) return { end, why: ONLY_ONE };
      return { end };
    }
    const list = known.names[LISTS[registry ?? name]];
    if (list) {
      const id = word.replace(/[[{].*$/s, "");
      // 标签、别的命名空间不在表里。 / Tags and other namespaces are not in the lists.
      if (!/^[#*]/.test(id) && (id.startsWith("minecraft:") || !id.includes(":")) && !list.includes(bare(id))) return { end, why: UNKNOWN(id) };
    }
    return { end };
  }

  /** 一条能走通的路，或者走得最远的那条。 */
  interface Walk {
    parts: { from: number; to: number; tone: "word" | "value" | "bad" }[];
    /** 最后停在哪、在写哪几种东西。 */
    at: number;
    here: readonly Node[];
    path: string;
    error: { at: number; why: Text } | null;
    ready: boolean;
  }

  function walk(here: readonly Node[], text: string, from: number, path: string, known: Known): Walk {
    const rest = text.slice(from);
    const none = { parts: [], at: from, here, path, error: null, ready: false };
    if (!rest) return none;
    const { end: wordEnd } = chunk(text, from);
    const word = text.slice(from, wordEnd);
    if (here === roots && !rootOf.has(word)) {
      if (known.plugins.has(word)) {
        const parts: Walk["parts"] = [{ from, to: wordEnd, tone: "word" }];
        if (wordEnd < text.length) parts.push({ from: wordEnd + 1, to: text.length, tone: "value" });
        return { ...none, parts, ready: true };
      }
      return { ...none, parts: [{ from, to: wordEnd, tone: "bad" }], error: { at: from, why: NO_COMMAND(word) } };
    }
    // 有这个词就只走它，和游戏里一样先认词再认参数。 / A literal that matches wins over arguments.
    const literal = here.find((node) => node[1] < 0 && node[0] === word);
    let best: Walk | null = null;
    // 名字是纯数字的玩家也有，但 `tp Alex 10 64 -20` 里的 10 是坐标。 / A bare number is a coordinate where one fits.
    const spots = /^[~^\d-][\d.-]*$/.test(word) ? here.filter((node) => NUMBERS[kindOf(node)?.[0] ?? ""]) : [];
    for (const node of literal ? [literal] : spots.length ? spots : here.filter((node) => node[1] >= 0)) {
      const { end, why, at = from, open } = take(node, text, from, known);
      const tone = node[1] < 0 ? "word" : "value";
      let found: Walk;
      if (why) found = { ...none, parts: [{ from, to: at, tone }, { from: at, to: end, tone: "bad" }], error: { at, why } };
      else if (end >= text.length) found = { ...none, parts: [{ from, to: end, tone }], ready: !open && node[2] === 1 };
      else {
        const after = next(node);
        const deeper = `${path}${path && " "}${node[0]}`;
        if (!after.length) {
          const extra = text.slice(end + 1).trim();
          found = {
            ...none, parts: [{ from, to: end, tone }, { from: end + 1, to: text.length, tone: "bad" }],
            ready: !extra && node[2] === 1, at: end + 1, here: [], error: extra ? { at: end + 1, why: TOO_MUCH } : null,
          };
        } else {
          const inside = walk(after, text, end + 1, node[4] ? (node[4] === "*" ? "" : node[4]) : deeper, known);
          found = { ...inside, parts: [{ from, to: end, tone }, ...inside.parts], ready: inside.ready || (end + 1 >= text.length && node[2] === 1) };
        }
      }
      if (!best || (best.error && (!found.error || found.error.at > best.error.at || found.at > best.at))) best = found;
    }
    return best ?? { ...none, parts: [{ from, to: wordEnd, tone: "bad" }], error: { at: from, why: here.length ? NO_WORD(word) : TOO_MUCH } };
  }

  const label = (node: Node) => {
    const kind = kindOf(node);
    if (!kind) return node[0];
    const [name, { type, registry } = {}] = kind;
    const said = ARGUMENTS[node[0]] ?? KINDS[registry ?? (name === "entity" && type === "players" ? "players" : name)];
    return said ? t(said) : node[0];
  };
  const shown = (node: Node, must: boolean) => (node[1] < 0 ? (must ? node[0] : `[${node[0]}]`) : must ? `<${label(node)}>` : `[${label(node)}]`);

  /** 从正在写的这一项往后，只有一条路时一直写下去。 */
  function usage(here: readonly Node[]): string[] {
    // 有要填的就说要填什么，词都在补全里。 / Literals are offered below, so the arguments are named.
    const first = here.find((node) => node[1] >= 0) ?? (here.length === 1 ? here[0] : undefined);
    if (!first) return [];
    const out = [shown(first, true)];
    let node = first;
    for (let depth = 0; depth < 5; depth += 1) {
      if (node[4]) return node[4] === "*" ? [...out, t("<命令>", "<command>")] : [...out, "…"];
      const after = childrenOf(node);
      if (!after.length) break;
      const must = node[2] !== 1;
      if (after.length > 1) {
        const words = after.every((each) => each[1] < 0) && after.length <= 4 && after.map((each) => each[0]).join("|");
        out.push(words ? (must ? words : `[${words}]`) : "…");
        break;
      }
      node = after[0];
      out.push(shown(node, must));
    }
    return out;
  }

  /** 这个参数能填哪些。 */
  function values(node: Node, path: string, known: Known): readonly string[] {
    const [name, { type, amount, registry } = {}] = kindOf(node)!;
    if (name === "entity" || name === "score_holder") {
      const one = amount === "single";
      const some = type === "players" ? (one ? ["@p", "@r"] : ["@a", "@p", "@r"]) : one ? ["@p", "@n", "@r"] : ["@a", "@e", "@p", "@n", "@r"];
      return [...known.online, ...some];
    }
    if (name === "game_profile") {
      if (path === "pardon") return known.banned;
      if (path === "deop") return known.operators;
      if (path === "whitelist remove") return known.whitelisted;
      return known.online;
    }
    if (name === "dimension") return known.dimensions;
    if (NUMBERS[name]) return ["~"];
    return MARKS[node[0]] ?? FIXED[name] ?? OFFERED[name] ?? known.names[LISTS[registry ?? name]] ?? [];
  }

  /** 最多提这么多，再多打两个字更快。 */
  const MOST = 80;

  function options(here: readonly Node[], text: string, from: number, path: string, known: Known): Option[] {
    let start = from;
    const found: (Option & { rank: number })[] = [];
    const typed = text.slice(from);
    const small = typed.toLowerCase();
    const more = (node: Node) => next(node).length > 0;
    for (const node of here) {
      if (node[1] < 0) {
        const own = here === roots ? node[0] : `${path} ${node[0]}`;
        const hint = HINTS[own] ? t(HINTS[own]) : "";
        const starts = node[0].startsWith(small);
        // 只记得它是做什么的也找得到：`/传送`。 / Found by what it does as well.
        if (starts || (here === roots && small.length > 0 && hint.toLowerCase().includes(small))) {
          found.push({ text: node[0], from, more: more(node), hint, rank: starts ? 0 : 1 });
        }
        continue;
      }
      const numbers = NUMBERS[kindOf(node)![0]];
      let own = typed;
      if (numbers) {
        // 一项里有好几个数，只补正在写的那个。 / One argument of several numbers: complete the current one.
        const words = typed.split(" ");
        own = words.at(-1)!;
        start = text.length - own.length;
        if (own) continue;
      }
      const word = own.toLowerCase().replace(/^minecraft:/, "");
      for (const value of values(node, path, known)) {
        const name = value.toLowerCase();
        if (!fits(word, bare(name))) continue;
        const said = HINTS[`${path} ${value}`] ?? HINTS[value];
        const hint = said ? t(said) : "";
        const last = !numbers || typed.split(" ").length === numbers;
        found.push({ text: bare(value), from: start, more: last ? more(node) : true, hint, rank: bare(name).startsWith(word) ? 0 : 1 });
        if (found.length > 400) break;
      }
    }
    if (here === roots) {
      for (const [name, plugin] of known.plugins) {
        // 短名字可能被游戏自己的或者别的插件占着，填进去的是带插件名的那个。
        // The short name may belong to someone else, so the full one is filled in.
        if (name.includes(":") && (name.startsWith(small) || name.split(":")[1].startsWith(small))) {
          found.push({ text: name, from, more: true, hint: t(`插件 ${plugin}`, `Plugin ${plugin}`), rank: 1 });
        }
      }
    }
    const order = here === roots ? Object.keys(HINTS) : [];
    const place = (option: Option) => { const at = order.indexOf(option.text); return at < 0 ? order.length : at; };
    return found
      .filter((option) => option.text !== typed)
      .sort((a, b) => a.rank - b.rank || place(a) - place(b))
      .slice(0, MOST)
      .map(({ rank: _, ...option }) => option);
  }

  /** `line` 不带开头的 `/`。`cursor` 是光标在哪，补全看它前面的。 */
  return function read(line: string, cursor: number, known: Known): Reading {
    const whole = walk(roots, line, 0, "", known);
    const upTo = cursor < line.length ? walk(roots, line.slice(0, cursor), 0, "", known) : whole;
    const found = options(upTo.here, line.slice(0, cursor), upTo.at, upTo.path, known);
    // 正在打的词还没打完，对得上前几个字就不算错。 / A word still being typed is not wrong yet.
    const typing = whole.error !== null && cursor === line.length && found.length > 0 && whole.at === whole.error.at && !line.slice(whole.error.at).includes(" ");
    const error = typing || !whole.error ? null : { at: whole.error.at, why: t(whole.error.why) };
    return {
      parts: typing ? whole.parts.map((part) => (part.tone === "bad" ? { ...part, tone: "value" as const } : part)) : whole.parts,
      usage: usage(upTo.here),
      options: found,
      error,
      ready: whole.ready && !error,
    };
  };
}
export type Read = ReturnType<typeof reader>;
