import { type ReactNode, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import type { PluginsView, PluginView } from "../../api";
import { go, hrefTo } from "../../app/route";
import { formatList, formatMs, formatNumber, n, t } from "../../i18n";
import { averageMs, commandText, stateSummary } from "../../lib/plugins";
import { pluginRelations } from "../../lib/pluginRelations";
import { Block, Button, copyText, Dim, Facts, Fold, Grow, Icon, Line, Link, media, Stack, Tag, tip, Window } from "../../ui";
import { Files } from "./Files";
import { flip } from "./flip";
import { RemoveDialog } from "./Remove";
import { platform, Trouble } from "./trouble";
import { costText, faceOf, HEAVY_MS, inTrouble, inUse, nameOf, pendingText } from "./words";

const Sheet = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  grid-template-rows: auto minmax(0, 1fr);
  gap: 14px 20px;
  min-height: 0;

  & > header {
    grid-column: 1 / -1;
  }

  ${media.narrow} {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: none;
  }
`;

const Codes = styled.ul`
  display: flex;
  flex-wrap: wrap;
  gap: 6px;

  & button {
    min-height: 32px;
    padding: 0 10px;
    border: 2px solid #000000;
    background: rgb(0 0 0 / 0.5);
    font-family: var(--mono);
    font-size: 14px;
    text-align: start;
    text-shadow: none;
    overflow-wrap: anywhere;
  }

  ${media.touch} {
    & button {
      min-height: 44px;
    }
  }

  ${media.mouse} {
    & button:hover {
      border-color: var(--edge);
      background: rgb(255 255 255 / 0.14);
    }
  }

  & button:active {
    transform: translateY(2px);
  }
`;

function Copyable({ all, said }: { all: readonly string[]; said: (text: string) => string }) {
  return (
    <Codes>
      {all.map((text) => (
        <li key={text}><button type="button" {...tip(t("点一下复制", "Click to copy"))} onClick={() => void copyText(text, said(text))}>{text}</button></li>
      ))}
    </Codes>
  );
}

/** 一个插件：出了什么事、能做什么、靠谁、占多少，右边是它的配置。 / One plugin, with its settings beside it. */
export function Detail({ plugin, view, files }: { plugin: PluginView; view: PluginsView; files: boolean }) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const paper = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLDivElement>(null);
  const used = inUse(plugin);
  const waiting = pendingText(plugin);
  const name = nameOf(plugin);
  const broken = plugin.state === "skipped" && inTrouble(plugin);
  const configurable = plugin.reason !== "manifest" && plugin.reason !== "duplicateId" && Boolean(plugin.id);
  // 从列表点进来从头看起，焦点落在返回上；点的是「配置」就直接到配置那块。回去时还在原来那一行。
  // Opens at the top with focus on Back, or at the settings; going back returns to the same row.
  useEffect(() => {
    const main = back.current?.closest("main");
    const was = main?.scrollTop ?? 0;
    if (files) paper.current?.scrollIntoView({ block: "start" });
    else main?.scrollTo(0, 0);
    (files ? paper : back).current?.querySelector<HTMLElement>("button, a, textarea")?.focus({ preventScroll: true });
    return () => {
      main?.scrollTo(0, was);
      if (document.activeElement === document.body) {
        document.querySelector<HTMLElement>(`#main a[href="${CSS.escape(hrefTo("plugins", plugin.file))}"]`)?.focus();
      }
    };
  }, [plugin.file, files]);
  const remove = plugin.pending !== "remove";
  return (
    <Sheet>
      <header ref={back}>
        <Window>
          <Line $gap={14}>
            <Button size="small" icon="back" onClick={() => go("plugins")}>{t("返回", "Back")}</Button>
            <Icon name={broken ? "barrier" : faceOf(plugin.id || plugin.file)} />
            <Grow style={{ flexBasis: 220 }}>
              <h2>{name}</h2>
              <Dim>{[plugin.version, plugin.authors.length > 0 && t(`${formatList(plugin.authors)} 做的`, `by ${formatList(plugin.authors)}`)].filter(Boolean).join(t("，", ", "))}</Dim>
            </Grow>
            <Tag tone={inTrouble(plugin) ? "bad" : plugin.state === "enabled" ? "good" : "plain"}>{stateSummary(plugin)}</Tag>
            {waiting && <Tag tone="wait">{waiting}</Tag>}
            {remove && !broken && plugin.pending !== "install" && (
              <Button size="small" icon={used ? "pause" : "play"} busy={busy} onClick={async () => { setBusy(true); await flip(plugin, !used); setBusy(false); }}>
                {used ? t("停用", "Turn off") : t("启用", "Turn on")}
              </Button>
            )}
            {remove && <Button size="small" tone="redstone" icon="trash" onClick={() => setAsking(true)}>{t("删除…", "Delete…")}</Button>}
          </Line>
        </Window>
      </header>
      <Window fill label={name}>
        <Stack>
          <Trouble plugin={plugin} all={view.plugins} />
          {plugin.description && <p>{plugin.description}</p>}
          {plugin.pending === "remove" && <Dim>{t("反悔的话，把包再装一次就行。", "Changed your mind? Install the package again.")}</Dim>}
          {plugin.state === "enabled" && (
            <p>
              {costText(plugin.msPerTick)}
              <Dim>{plugin.msPerTick >= HEAVY_MS
                ? t("，有点多。一刻一共 50 毫秒，用完了服务器就会卡。", ", which is a lot. A tick has 50 ms; past that the server lags.")
                : t("，一刻一共 50 毫秒，不碍事。", ". A tick has 50 ms, so it is no burden.")}</Dim>
            </p>
          )}
          {plugin.commands.length > 0 && (
            <Block title={t("命令", "Commands")}><Copyable all={plugin.commands.map(commandText)} said={(text) => t(`${text} 复制好了`, `${text} copied`)} /></Block>
          )}
          {plugin.permissions.length > 0 && (
            <Block title={t("权限", "Permissions")}><Copyable all={plugin.permissions} said={(text) => t(`${text} 复制好了`, `${text} copied`)} /></Block>
          )}
          <Relations plugin={plugin} all={view.plugins} />
          <ForAuthors plugin={plugin} />
        </Stack>
      </Window>
      <div ref={paper} style={{ display: "grid", minHeight: 0 }}>
        <Window fill title={t("配置", "Settings")}>
          {configurable ? <Files key={plugin.id} plugin={plugin} /> : <Dim>{t("这一份读不出来，先看左边怎么办。", "This copy cannot be read. See what to do about it first.")}</Dim>}
        </Window>
      </div>
      {asking && <RemoveDialog plugin={plugin} all={view.plugins} onClose={() => setAsking(false)} onDone={() => { if (!view.running) go("plugins"); }} />}
    </Sheet>
  );
}

function Relations({ plugin, all }: { plugin: PluginView; all: PluginView[] }) {
  const { required, optional, dependents } = pluginRelations(all, plugin);
  const row = ({ id, requirement, target, issue }: (typeof required)[number], own: boolean): ReactNode => (
    <li key={id}>
      {target ? <Link href={hrefTo("plugins", target.file)}>{nameOf(target)}</Link> : id}{" "}
      <Dim>
        {[
          own && requirement !== "*" && t(`要 ${requirement}`, `needs ${requirement}`),
          issue === "missing" && t("没装", "not installed"),
          issue === "duplicate" && t("有好几份", "more than one copy"),
          issue === "broken" && t("那一份坏了", "that copy is broken"),
          target?.state === "skipped" && t("没在跑", "not running"),
        ].filter(Boolean).join(t("，", ", "))}
      </Dim>
    </li>
  );
  if (!required.length && !optional.length && !dependents.length) return null;
  return (
    <>
      {required.length > 0 && <Block title={t("要先有这些", "Needs")}><ul>{required.map((each) => row(each, true))}</ul></Block>}
      {optional.length > 0 && <Block title={t("有了更好，没有也行", "Works better with")}><ul>{optional.map((each) => row(each, true))}</ul></Block>}
      {dependents.length > 0 && <Block title={t("这些要靠它", "Needed by")}><ul>{dependents.map((each) => row(each, false))}</ul></Block>}
    </>
  );
}

function ForAuthors({ plugin }: { plugin: PluginView }) {
  const [open, setOpen] = useState(false);
  const callback = averageMs(plugin.callbackNanos, plugin.callbackCalls);
  const task = averageMs(plugin.asyncNanos, plugin.asyncCalls);
  const each = (ms: number) => (ms < 1 ? t(`${formatNumber(ms * 1000)} 微秒`, `${formatNumber(ms * 1000)} µs`) : formatMs(ms));
  return (
    <Fold title={t("给开发者", "For developers")} icon="terminal" open={open} onToggle={() => setOpen(!open)}>
      <Facts items={[
        ["ID", plugin.id || "—"],
        [t("文件", "File"), plugin.source.path],
        plugin.abi !== "" && [t("插件接口", "Plugin interface"), plugin.abi],
        plugin.targets.length > 0 && [t("做给哪些机器", "Built for"), formatList(plugin.targets.map(platform))],
        plugin.datapack !== null && [t("数据包", "Data pack"), plugin.datapack],
        plugin.channels.length > 0 && [t("消息通道", "Message channels"), formatList(plugin.channels)],
        callback !== null && [t("回调", "Callbacks"), t(`${formatNumber(plugin.callbackCalls)} 次，平均 ${each(callback)}`, `${n(plugin.callbackCalls, "call")}, ${each(callback)} on average`)],
        task !== null && [t("后台任务", "Background tasks"), t(`${formatNumber(plugin.asyncCalls)} 次，平均 ${each(task)}`, `${n(plugin.asyncCalls, "task")}, ${each(task)} on average`)],
      ]} />
    </Fold>
  );
}
