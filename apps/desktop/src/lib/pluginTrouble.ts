import type { PluginFacts, PluginsView, PluginView, SkipReasonName } from "../api";
import { nameOf } from "./plugins.ts";

/** 为什么，和怎么办。 / What went wrong and what to do about it. */
export interface Told {
  why: string;
  fix: string;
}

const SYSTEMS: readonly [part: string, name: string][] = [["windows", "Windows"], ["darwin", "macOS"], ["musl", "Linux musl"], ["linux", "Linux"]];
const CHIPS: Record<string, string> = { x86_64: "x64", aarch64: "ARM64" };
/** `aarch64-apple-darwin` 说成 macOS ARM64。认不出的照原样。 */
export function platform(triple: string) {
  const system = SYSTEMS.find(([part]) => triple.includes(part));
  const chip = triple.split("-")[0];
  return system ? `${system[1]} ${CHIPS[chip] ?? chip}` : triple;
}

function newer(a: string, b: string) {
  const [x, y] = [a, b].map((version) => version.split(".").map(Number));
  return x[0] === y[0] ? (x[1] ?? 0) > (y[1] ?? 0) : x[0] > y[0];
}

const LAYOUTS: Record<Extract<PluginFacts, { kind: "layout" }>["found"], Told> = {
  bundle: { why: "这个压缩包里装着好几个插件。", fix: "先解开它，再把里面的 zip 一个个装。" },
  folder: { why: "包里多套了一层文件夹。", fix: "解开它，进到有 plugin.toml 的那一层，把那里的东西重新打成 zip。" },
  nothing: { why: "这不是 Bamboo 的插件包，里面没有 plugin.toml。", fix: "看看是不是下错了文件。Bukkit、Paper、Fabric 的插件和模组在这里用不了。" },
  unsafe: { why: "包里有的文件会写到插件文件夹外面，或者互相盖掉。", fix: "别用这个包，去作者那里重新下载。" },
  huge: { why: "包解开以后太大，或者文件太多。", fix: "去作者那里重新下载，还是这样就告诉作者。" },
  damaged: { why: "文件坏了，读不全。", fix: "多半是没下载完，重新下载一次。" },
};

const OTHER_BUILD = "去作者那里下载这台电脑能用的那一份。";

function fromFacts(facts: PluginFacts, all: readonly PluginView[]): Told {
  const called = (id: string) => `「${nameOf(all.find((plugin) => plugin.id === id) ?? { id, name: "", file: id })}」`;
  switch (facts.kind) {
    case "manifest": {
      const where = [facts.line !== null ? `第 ${facts.line} 行` : facts.key && "里", facts.key && `「${facts.key}」`].filter(Boolean).join("");
      return {
        why: `它的 plugin.toml ${where}写错了。`,
        fix: "自己写的插件照着改；别人的，去作者那里重新下载。",
      };
    }
    case "layout":
      return LAYOUTS[facts.found];
    case "duplicateId":
      return { why: `同一个插件还有一份「${facts.other}」（${facts.otherVersion}）。`, fix: "只留一份，把不要的那份删掉。" };
    case "abi":
      return newer(facts.host, facts.needs)
        ? { why: `它是给旧版 Bamboo 做的（插件接口 ${facts.needs}，现在是 ${facts.host}）。`, fix: "去作者那里找新一点的版本。" }
        : { why: `它要更新的 Bamboo（插件接口 ${facts.needs}，现在是 ${facts.host}）。`, fix: "更新 Bamboo，或者装这个插件早一点的版本。" };
    case "missingLibrary":
      // 平台是对的，文件名不是 `lib插件id` 那个。 / Right platform, wrong file name.
      if (facts.has.includes(facts.wanted)) return { why: "包里程序的文件名和插件的 id 对不上。", fix: "包打错了，请作者重新打一个。" };
      return {
        why: `包里没有 ${platform(facts.wanted)} 能用的${facts.has.length ? `，只有 ${facts.has.map(platform).join("、")} 的` : ""}。`,
        fix: OTHER_BUILD,
      };
    case "badLibrary":
      if (facts.why === "entry") return { why: "里面的程序不是 Bamboo 插件。", fix: "看看是不是下错了文件。" };
      if (facts.why === "glibc") return { why: `它要更新的系统（glibc ${facts.found}）。`, fix: "升级服务器的系统，或者请作者出一份旧系统能用的。" };
      if (!facts.found) return { why: "里面的程序认不出来，多半是坏了。", fix: OTHER_BUILD };
      return { why: `里面的程序是给别的${facts.why === "system" ? "系统" : " CPU "}做的（${facts.found}）。`, fix: OTHER_BUILD };
    case "dependency":
      return {
        why: facts.needs.map(({ id, requirement, installed, off }) => {
          if (off) return `它要用${called(id)}，那个插件停用着。`;
          if (installed === null) return `它要先有${called(id)}${requirement === "*" ? "" : `（版本 ${requirement}）`}，还没装。`;
          // 版本够还缺，是前置插件自己没装上。 / Present and yet missing: that plugin did not load itself.
          return all.some((plugin) => plugin.id === id && plugin.state === "skipped" && plugin.reason !== "turnedOff")
            ? `它要用${called(id)}，那个插件自己也没装上。`
            : `它要${called(id)}的 ${requirement} 版本，装着的是 ${installed}。`;
        }).join(""),
        fix: facts.needs.every(({ off }) => off) ? "把前置插件启用，再重启。" : "把前置插件装好，或者换成合适的版本，再重启。",
      };
    case "cycle":
      return { why: `几个插件互相等着对方先装上：${facts.ids.map(called).join("、")}。`, fix: "停用其中一个，或者告诉它们的作者。" };
  }
}

/** 没装上、装不了的原因。 / Why it is not loaded, or cannot be installed. */
export function explain(reason: SkipReasonName | null, facts: PluginFacts | null, all: readonly PluginView[]): Told {
  if (facts) return fromFacts(facts, all);
  if (reason === "loadFailed") return { why: "它装到一半自己报错了。", fix: "多半是它的配置写错了，看看下面的原文，改好以后重启。" };
  return { why: "它没装上。", fix: "重启会再试一次。还是这样，把下面的原文发给作者。" };
}

/** 一个插件现在出了什么事；没事是 null。`mild` 是还在跑，只是有几次没做成。 */
export function troubleOf(plugin: PluginView, all: readonly PluginView[]): (Told & { mild: boolean; original: string | null }) | null {
  if (plugin.state === "disabled") {
    return {
      why: "它跑着跑着出错，被停下来了。别的插件和世界不受影响。",
      fix: "重启会再试一次。还是这样，把下面的原文发给作者。",
      mild: false,
      original: plugin.detail,
    };
  }
  if (plugin.state === "skipped" && plugin.reason !== "turnedOff") {
    return { ...explain(plugin.reason, plugin.facts, all), mild: false, original: plugin.detail };
  }
  if (plugin.errors > 0) {
    return {
      why: `它有 ${plugin.errors} 次没做成事。插件还在跑，只是那几次没有结果。`,
      fix: "偶尔一次不用管。一直在涨的话，把下面的原文发给作者。",
      mild: true,
      original: plugin.lastError || null,
    };
  }
  return null;
}

type Stray = PluginsView["strays"][number];
/** 放错地方的文件。 / Files that do not belong in the plugin folder. */
export const STRAYS: Record<Stray["why"], Told & { short: string }> = {
  bukkit: {
    short: "Bukkit 插件，用不了",
    why: "这是给 Bukkit、Paper 做的插件，Bamboo 用不了。",
    fix: "去看看作者有没有出 Bamboo 版。没有的话，把它从插件目录里拿走就行。",
  },
  library: {
    short: "只有一个程序文件，装不上",
    why: "这是插件里的程序文件，单独一个装不上，还缺 plugin.toml。",
    fix: "去作者那里下载完整的 zip 包，再点「装插件」。",
  },
  folder: {
    short: "多套了一层文件夹",
    why: "这个文件夹里还套着一层，插件在更里面。",
    fix: "把里面有 plugin.toml 的那个文件夹直接放进插件目录。",
  },
  component: {
    short: "组件，要换个地方放",
    why: "这是 .wasm 组件，不能直接放在插件目录里。",
    fix: "挪到插件目录里的 wasm_host/plugins/，再重启。要先装着 wasm_host 这个插件。",
  },
};
