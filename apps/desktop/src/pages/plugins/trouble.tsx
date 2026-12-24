import { createContext, type ReactNode, useContext, useState } from "react";
import styled from "styled-components";

import type { PluginFacts, PluginView, SkipReasonName } from "../../api";
import { hrefTo } from "../../app/route";
import { formatList, n, t } from "../../i18n";
import { Button, copyText, Dim, Fold, Link, Notice, Stack } from "../../ui";
import { nameOf } from "./words";

/** 为什么，和怎么办。 / What went wrong and what to do about it. */
interface Told {
  why: ReactNode;
  fix?: ReactNode;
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

function layout(found: Extract<PluginFacts, { kind: "layout" }>["found"]): Told {
  switch (found) {
    case "bundle":
      return { why: t("这个压缩包里装着好几个插件。", "This archive holds several plugins."), fix: t("先解开它，再把里面的 zip 一个个装。", "Unpack it and install the zips inside one by one.") };
    case "folder":
      return { why: t("包里多套了一层文件夹。", "The files are wrapped in an extra folder."), fix: t("解开它，进到有 plugin.toml 的那一层，把那里的东西重新打成 zip。", "Unpack it, go to the folder that has plugin.toml and zip what is there.") };
    case "nothing":
      return { why: t("这不是 Bamboo 的插件包，里面没有 plugin.toml。", "This is not a Bamboo plugin package: it has no plugin.toml."), fix: t("看看是不是下错了文件。Bukkit、Paper、Fabric 的插件和模组在这里用不了。", "Check that you downloaded the right file. Bukkit, Paper and Fabric plugins and mods do not work here.") };
    case "unsafe":
      return { why: t("包里有的文件会写到插件文件夹外面，或者互相盖掉。", "Some files in it would land outside the plugin folder or overwrite each other."), fix: t("别用这个包，去作者那里重新下载。", "Do not use this package; download it again from the author.") };
    case "huge":
      return { why: t("包解开以后太大，或者文件太多。", "Unpacked, it is too large or has too many files."), fix: t("去作者那里重新下载；还是这样就告诉作者。", "Download it again from the author, and tell them if it stays that way.") };
    case "damaged":
      return { why: t("文件坏了，读不全。", "The file is damaged."), fix: t("多半是没下载完，重新下载一次。", "It probably did not download completely. Download it again.") };
  }
}

/** 列表里整行已经是一个链接，里面就只写名字。 / Inside a row that is itself a link, names are plain. */
const Plain = createContext(false);

/** 按 id 找得到就能点过去。 */
function Name({ id, all }: { id: string; all: readonly PluginView[] }) {
  const plain = useContext(Plain);
  const found = all.find((plugin) => plugin.id === id);
  if (!found) return <>{id}</>;
  return plain ? <>{nameOf(found)}</> : <Link href={hrefTo("plugins", id)}>{nameOf(found)}</Link>;
}

function dependency(needs: Extract<PluginFacts, { kind: "dependency" }>["needs"], all: readonly PluginView[]): Told {
  return {
    why: needs.map(({ id, requirement, installed, off }, index) => {
      const name = <Name id={id} all={all} />;
      // 版本够还缺，是前置插件自己没装上。 / Present and yet missing: the plugin it needs did not load itself.
      const broken = all.some((plugin) => plugin.id === id && plugin.state === "skipped" && plugin.reason !== "turnedOff");
      return (
        <span key={id}>
          {index > 0 && t("", " ")}
          {off ? t(<>它要用「{name}」，那个插件停用着。</>, <>It needs {name}, which is turned off.</>)
            : installed === null ? t(<>它要先有「{name}」（版本 {requirement}），还没装。</>, <>It needs {name} (version {requirement}), which is not installed.</>)
            : broken ? t(<>它要用「{name}」，那个插件自己也没装上。</>, <>It needs {name}, which did not load either.</>)
            : t(<>它要「{name}」的 {requirement} 版本，装着的是 {installed}。</>, <>It needs {name} version {requirement}; {installed} is installed.</>)}
        </span>
      );
    }),
    fix: needs.every(({ off }) => off) ? t("把前置插件启用，再重启。", "Turn that plugin on and restart.") : t("把前置插件装好，或者换成合适的版本，再重启。", "Install it, or a version that fits, and restart."),
  };
}

function fromFacts(facts: PluginFacts, all: readonly PluginView[]): Told {
  switch (facts.kind) {
    case "manifest": {
      const { line, key } = facts;
      return {
        why: line === null
          ? key ? t(`它的 plugin.toml 里「${key}」写错了。`, `"${key}" in its plugin.toml is wrong.`) : t("它的 plugin.toml 写错了。", "Its plugin.toml has a mistake.")
          : key ? t(`它的 plugin.toml 第 ${line} 行「${key}」写错了。`, `"${key}" on line ${line} of its plugin.toml is wrong.`) : t(`它的 plugin.toml 第 ${line} 行写错了。`, `Line ${line} of its plugin.toml is wrong.`),
        fix: t("自己写的插件照这一行改；别人的，去作者那里重新下载。", "Fix that line if the plugin is yours; otherwise download it again from the author."),
      };
    }
    case "layout":
      return layout(facts.found);
    case "duplicateId":
      return {
        why: t(`同一个插件还有一份「${facts.other}」（${facts.otherVersion}）。`, `The same plugin is also there as "${facts.other}" (${facts.otherVersion}).`),
        fix: t("只留一份：把不要的那份删掉。", "Keep one and delete the other."),
      };
    case "abi": {
      const old = newer(facts.host, facts.needs);
      return {
        why: old
          ? t(`它是给旧版 Bamboo 做的（插件接口 ${facts.needs}，现在是 ${facts.host}）。`, `It was made for an older Bamboo (plugin interface ${facts.needs}; this is ${facts.host}).`)
          : t(`它要更新的 Bamboo（插件接口 ${facts.needs}，现在是 ${facts.host}）。`, `It needs a newer Bamboo (plugin interface ${facts.needs}; this is ${facts.host}).`),
        fix: old ? t("去作者那里找新一点的版本。", "Look for a newer version from its author.") : t("更新 Bamboo，或者装这个插件早一点的版本。", "Update Bamboo, or install an earlier version of this plugin."),
      };
    }
    case "missingLibrary":
      return {
        why: facts.has.length
          ? t(`包里没有 ${platform(facts.wanted)} 能用的，只有 ${formatList(facts.has.map(platform))} 的。`, `It is not built for ${platform(facts.wanted)}, only for ${formatList(facts.has.map(platform))}.`)
          : t(`包里没有 ${platform(facts.wanted)} 能用的。`, `It is not built for ${platform(facts.wanted)}.`),
        fix: t("去作者那里下载这台机器用的那一份。", "Download the one for this machine from its author."),
      };
    case "badLibrary":
      if (facts.why === "entry") return { why: t("里面的库不是 Bamboo 插件。", "The library inside is not a Bamboo plugin."), fix: t("看看是不是下错了文件。", "Check that you downloaded the right file.") };
      if (facts.why === "glibc") return { why: t(`它要更新的系统（glibc ${facts.found}）。`, `It needs a newer system (glibc ${facts.found}).`), fix: t("升级服务器的系统，或者请作者出一份旧系统能用的。", "Upgrade the server's system, or ask the author for a build that runs on older ones.") };
      return {
        why: facts.why === "system" ? t(`里面的库是给别的系统的（${facts.found}）。`, `The library inside is for another system (${facts.found}).`) : t(`里面的库是给别的处理器的（${facts.found}）。`, `The library inside is for another processor (${facts.found}).`),
        fix: t("去作者那里下载这台机器用的那一份。", "Download the one for this machine from its author."),
      };
    case "dependency":
      return dependency(facts.needs, all);
    case "cycle":
      return {
        why: t(<>几个插件互相等着对方先装上：{facts.ids.map((id, i) => <span key={id}>{i > 0 && "、"}<Name id={id} all={all} /></span>)}。</>, <>These plugins each wait for the other to load first: {facts.ids.map((id, i) => <span key={id}>{i > 0 && ", "}<Name id={id} all={all} /></span>)}.</>),
        fix: t("停用其中一个，或者告诉它们的作者。", "Turn one of them off, or tell their authors."),
      };
  }
}

const RESTARTS = () => t("重启会再试一次。还是这样，把下面的原文发给作者。", "A restart tries again. If it happens again, send the text below to its author.");

/** 没装上、装不了的原因。 / Why it is not loaded, or cannot be installed. */
export function explain(reason: SkipReasonName | null, facts: PluginFacts | null, all: readonly PluginView[]): Told {
  if (facts) return fromFacts(facts, all);
  if (reason === "loadFailed") return { why: t("它装到一半自己报错了。", "It reported an error while loading."), fix: t("多半是它的配置写错了，看看下面的原文。改好以后重启。", "Most often its settings are wrong; see the text below. Restart after fixing it.") };
  return { why: t("它没装上。", "It did not load."), fix: RESTARTS() };
}

/** 列表里的一行红字。没事的是 null。 */
export function troubleLine(plugin: PluginView, all: readonly PluginView[]): ReactNode {
  if (plugin.state === "disabled") return t("出错停了，别的不受影响", "Stopped by an error; nothing else is affected");
  if (plugin.state === "skipped" && plugin.reason !== "turnedOff") return <Plain value>{explain(plugin.reason, plugin.facts, all).why}</Plain>;
  if (plugin.errors > 0) return t(`出过 ${plugin.errors} 次错，还在跑`, `${n(plugin.errors, "error")} so far, still running`);
  return null;
}

const Said = styled.pre`
  max-height: 180px;
  padding: 8px 10px;
  overflow: auto;
  background: rgb(0 0 0 / 0.5);
  font-family: var(--mono);
  font-size: 14px;
  line-height: 20px;
  text-shadow: none;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
`;

/** 插件自己说的英文原文，给作者看的，所以能一下复制走。 */
export function Original({ text, open: at = false }: { text: string; open?: boolean }) {
  const [open, setOpen] = useState(at);
  return (
    <Fold title={t("给作者看的原文", "The original text, for its author")} icon="scroll" open={open} onToggle={() => setOpen(!open)}>
      <Said>{text}</Said>
      <div><Button size="small" icon="copy" onClick={() => void copyText(text, t("复制好了", "Copied"))}>{t("复制", "Copy")}</Button></div>
    </Fold>
  );
}

/** 详情最上面：出了什么事、怎么办。没事就不画。 */
export function Trouble({ plugin, all }: { plugin: PluginView; all: readonly PluginView[] }) {
  if (plugin.state === "disabled") {
    return (
      <Stack $gap={8}>
        <Notice tone="bad">
          {t("它跑着跑着出错，被停下来了。别的插件和世界不受影响。", "It ran into an error and was stopped. Other plugins and the world are not affected.")}
          <br /><Dim>{RESTARTS()}</Dim>
        </Notice>
        {plugin.detail && <Original text={plugin.detail} open />}
      </Stack>
    );
  }
  if (plugin.state === "skipped" && plugin.reason !== "turnedOff") {
    const { why, fix } = explain(plugin.reason, plugin.facts, all);
    return (
      <Stack $gap={8}>
        <Notice tone="bad">{why}{fix && <><br /><Dim>{fix}</Dim></>}</Notice>
        {plugin.detail && <Original key={plugin.detail} text={plugin.detail} open={!plugin.facts} />}
      </Stack>
    );
  }
  if (plugin.errors > 0) {
    return (
      <Stack $gap={8}>
        <Notice tone="wait" icon="warning">
          {t(`它有 ${plugin.errors} 次没做成事。插件还在跑，只是那几次没有结果。`, `It failed at something ${n(plugin.errors, "time")}. The plugin is still running; only those attempts came to nothing.`)}
        </Notice>
        {plugin.lastError && <Original text={plugin.lastError} />}
      </Stack>
    );
  }
  return null;
}
