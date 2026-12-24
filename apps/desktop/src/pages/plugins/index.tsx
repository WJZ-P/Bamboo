import { useEffect, useState } from "react";
import styled from "styled-components";

import { changePluginsDir, devRestart, openPluginsDir, type PluginsView } from "../../api";
import { cancelRestart, restartLater, restartNow, whoLeaves } from "../../app/power";
import { go, useRoute } from "../../app/route";
import { errorText, t } from "../../i18n";
import { plugins } from "../../state/lists";
import { players } from "../../state/players";
import { server, usePhase } from "../../state/server";
import { ask, Button, ConfirmDialog, Dim, Empty, Grow, Line, media, MenuButton, Notice, SearchInput, Skeleton, Stack, Unseen, Window } from "../../ui";
import { Detail } from "./Detail";
import { useInstall } from "./Install";
import { Shelf } from "./Shelf";
import { told } from "./words";

/**
 * 插件。地址：`#/plugins`、`#/plugins/<文件名或 id>`、`…/files` 直接到配置。同一个 id 可能有几份，所以先认文件名；
 * 通知和搜索给的是 id，认得出在用的那一份。
 *
 * Plugins. An address names a file, or an id, which means the copy in use.
 */
const Page = styled.div`
  display: grid;
  grid-template-rows: auto minmax(0, 1fr) auto;
  gap: 14px;
  height: 100%;
  min-height: 480px;
  max-width: max(1240px, 78vw);
  margin: 0 auto;

  ${media.narrow} {
    grid-template-rows: none;
    align-content: start;
    height: auto;
  }
`;

/** 在用的那份排在前面。 */
const find = ({ plugins: all }: PluginsView, asked: string) =>
  all.find(({ file }) => file === asked) ?? all.find(({ id, state }) => id === asked && state !== "skipped") ?? all.find(({ id }) => id === asked);

/** 装着这么多个，才值得放一个搜索框。 */
const MANY = 8;

export default function PluginsPage() {
  const { value, error } = plugins.useAnswer();
  const { rest: [asked, part] } = useRoute();
  const phase = usePhase();
  const [search, setSearch] = useState("");
  const { choose, picking, parts } = useInstall(() => go("plugins"));
  // 开服、停服以后每个插件的样子都变了。 / A start or stop changes how every plugin stands.
  useEffect(() => {
    if (phase === "running" || phase === "stopped") void plugins.refresh();
  }, [phase]);

  if (!value) {
    return (
      <Page>
        <Unseen><h1>{t("插件", "Plugins")}</h1></Unseen>
        <Window>
          {error
            ? <Empty bad title={t("插件列表读不出来", "The plugins cannot be listed")} note={errorText(error)}><Button size="small" icon="restart" onClick={() => void plugins.refresh()}>{t("再试一次", "Try again")}</Button></Empty>
            : <Skeleton rows={5} rowHeight={88} />}
        </Window>
      </Page>
    );
  }
  const plugin = asked === undefined ? undefined : find(value, asked);
  const many = value.plugins.length > MANY;
  return (
    <Page>
      <Unseen><h1>{t("插件", "Plugins")}</h1></Unseen>
      {plugin ? <div /> : (
        <Stack>
          {Boolean(error) && <Notice tone="bad" action={<Button size="small" onClick={() => void plugins.refresh()}>{t("再试一次", "Try again")}</Button>}>{t("下面可能是旧的：", "This may be out of date: ")}{errorText(error)}</Notice>}
          {asked !== undefined && <Notice action={<Button size="small" onClick={() => go("plugins")}>{t("知道了", "All right")}</Button>}>{t(`没有「${asked}」这个插件了。`, `There is no plugin "${asked}" any more.`)}</Notice>}
          <Line>
            {many && <SearchInput label={t("找插件、命令、作者", "Find a plugin, command or author")} value={search} onChange={setSearch} style={{ maxWidth: 320 }} />}
            <Grow><Dim>{t("把插件的 zip 拖进来也能装。", "You can also drop a plugin zip here.")}</Dim></Grow>
          </Line>
        </Stack>
      )}
      {plugin
        ? <Detail key={plugin.file} plugin={plugin} view={value} files={part === "files"} />
        : <Shelf view={value} search={many ? search : ""} onChoose={() => void choose()} />}
      <Foot view={value} picking={picking} onChoose={() => void choose()} detail={plugin !== undefined} />
      {parts}
    </Page>
  );
}

function Foot({ view, picking, detail, onChoose }: { view: PluginsView; picking: boolean; detail: boolean; onChoose: () => void }) {
  const host = server.use((state) => state.snapshot?.host);
  const planned = server.use((state) => state.snapshot?.restartPlanned ?? false);
  const phase = usePhase();
  const [asking, setAsking] = useState(false);
  const count = view.plugins.filter(({ pending }) => pending).length;
  const waiting = view.restartNeeded && phase === "running";
  const desk = host?.openFolders ?? false;
  if (detail && !waiting) return null;
  return (
    <Line style={{ justifyContent: "center" }}>
      {!detail && <Button tone={waiting ? "stone" : "bamboo"} icon="plus" busy={picking} onClick={onChoose}>{t("装插件…", "Install a plugin…")}</Button>}
      {!detail && desk && <Button icon="folder" onClick={() => void told(openPluginsDir(), t("没打开", "Could not open it"))}>{t("打开插件文件夹", "Open the plugin folder")}</Button>}
      {!detail && (view.devRestart || host?.kind === "app") && (
        <MenuButton
          menuLabel={t("更多", "More")}
          items={[
            view.devRestart && {
              label: t("重装全部插件…", "Reload all plugins…"),
              icon: "restart",
              note: t("写插件时用，在玩的人会断开", "For plugin authors; disconnects players"),
              onClick: () => void ask({
                title: t("不断线重装全部插件？", "Reload all plugins?"),
                note: t("就是重启一次，多做一件事：把插件记在内存里的东西带过去，前提是插件支持。在玩的人会断开。平常用重启就行。", "A restart that also carries over what plugins hold in memory, if they support it. Players are disconnected. An ordinary restart is enough for everyday changes."),
                confirm: t("重装", "Reload"),
                run: async () => { await devRestart(); await plugins.refresh(); },
              }),
            },
            host?.kind === "app" && { label: t("换一个插件文件夹…", "Use another plugin folder…"), icon: "folder", note: view.directory, disabled: phase !== "stopped", onClick: () => void told(changePluginsDir(false).then((done) => { if (done) return plugins.refresh(); }), t("没换成", "Could not change it")) },
            host?.kind === "app" && { label: t("用回原来的文件夹", "Use the usual folder again"), icon: "undo", note: phase === "stopped" ? undefined : t("停服后才能换", "Only while the server is stopped"), disabled: phase !== "stopped", onClick: () => void told(changePluginsDir(true).then(() => plugins.refresh()), t("没换成", "Could not change it")) },
          ]}
        >
          {t("更多", "More")}
        </MenuButton>
      )}
      {waiting && (planned ? (
        <Button icon="clock" onClick={() => void cancelRestart()}>{t("没人时会重启，点这里取消", "Restarts once empty. Click to cancel")}</Button>
      ) : (
        <Button tone="bamboo" icon="restart" onClick={() => setAsking(true)}>
          {count ? t(`重启，让 ${count} 处改动生效`, `Restart to apply ${count === 1 ? "1 change" : `${count} changes`}`) : t("重启，让改动生效", "Restart to apply the changes")}
        </Button>
      ))}
      {asking && <RestartDialog onClose={() => setAsking(false)} />}
    </Line>
  );
}

function RestartDialog({ onClose }: { onClose: () => void }) {
  const crowd = players.use((view) => view.list.length);
  return (
    <ConfirmDialog
      title={t("现在重启？", "Restart now?")}
      note={t(`世界会先存好，一会儿就开回来。${whoLeaves()}`, `The world is saved first and the server comes right back. ${whoLeaves()}`)}
      confirm={t("现在重启", "Restart now")}
      extra={crowd > 0 && <Button icon="clock" onClick={() => { void restartLater(); onClose(); }}>{t("没人时再重启", "Once nobody is on")}</Button>}
      onConfirm={() => void restartNow()}
      onClose={onClose}
    />
  );
}
