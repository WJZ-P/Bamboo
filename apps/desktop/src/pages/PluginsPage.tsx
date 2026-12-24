import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { changePluginsDir, devRestart, listPlugins, openPluginsDir, type PluginView, type PluginsView } from "../api";
import { Glyph } from "../art/Pix";
import { useInstall } from "../components/plugins/InstallPlugin";
import { PluginDetail, StrayDetail } from "../components/plugins/PluginDetail";
import { PluginRelations } from "../components/plugins/PluginRelations";
import { useRestart } from "../components/server/PowerControls";
import { Button, ConfirmDialog, Panel, PanelHeader, SearchBox, StateMessage } from "../components/ui";
import { MAX_POLL_GAP_MS, PLUGIN_POLL_MS, pluginActivity, type PluginActivity, type PluginPoll } from "../lib/pluginActivity";
import { FILTER_LABELS, isTroubled, nameOf, pendingText, type PluginFilter, pluginResults, stateSummary } from "../lib/plugins";
import { STRAYS } from "../lib/pluginTrouble";
import { attention } from "../state/attention";
import { useServer } from "../state/ServerContext";
import { errorText, toastStore } from "../state/toastStore";
import { appear, enter, focusRing, selection, springy, textShadow, truncate, wellSurface } from "../theme/mixins";

const LIVE_FILTERS: PluginFilter[] = ["all", "enabled", "off", "troubled"];
const SCAN_FILTERS: PluginFilter[] = ["all", "ready", "off", "troubled"];

const Page = styled(Panel)`
  flex: 1;
  ${enter(0)}
`;

const Tools = styled.div`
  display: flex;
  align-items: center;
  gap: var(--gap);
  margin-bottom: var(--gap);
  color: ${({ theme }) => theme.color.textDim};
  @media (max-width: 600px) {
    flex-wrap: wrap;
    flex: none;
  }
`;

const Scan = styled.span`
  ${truncate}
  margin-right: auto;
  @media (max-width: 600px) {
    flex-basis: 100%;
    white-space: normal;
    overflow-wrap: anywhere;
    overflow-y: auto;
    max-height: 44px;
    line-height: 21px;
    font-size: 14px;
  }
`;

/** 手机上高度紧，不说这句。 */
const WhenStopped = styled.span`
  @media (max-width: 600px) { display: none; }
`;

const SearchBar = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--gap);
  margin-bottom: var(--gap);
  @media (max-width: 840px) { grid-template-columns: minmax(0, 1fr); }
`;

const StateBar = styled.div`
  ${wellSurface}
  display: flex;
`;

const StateButton = styled.button`
  display: flex;
  flex: 1 0 auto;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 4px 9px;
  min-height: 32px;
  border: none;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${focusRing}
  ${springy}
  &:hover { background: ${({ theme }) => theme.color.hover}; }
  &[aria-pressed="true"] {
    background: linear-gradient(rgba(0, 0, 0, 0.14), rgba(0, 0, 0, 0.14)) ${({ theme }) => theme.color.bamboo.face};
    box-shadow: inset 2px 2px #ffffff4d, inset -2px -3px #0005;
    color: ${({ theme }) => theme.color.bamboo.text};
  }
  @media (max-width: 600px) {
    flex: 1 1 0;
    flex-direction: column;
    gap: 0;
    padding-inline: 0;
    line-height: 18px;
    font-size: 14px;
  }
`;

const Columns = styled.div`
  display: grid;
  flex: 1;
  min-height: 0;
  grid-template-columns: clamp(260px, 30%, 380px) minmax(0, 1fr);
  @media (max-width: 680px) {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(110px, 28%) minmax(0, 1fr);
    &:has(> ul > li:only-child) { grid-template-rows: auto minmax(0, 1fr); }
  }
  gap: var(--gap);
`;

const List = styled.ul`
  ${wellSurface}
  margin: 0;
  padding: 4px;
  overflow-y: auto;
  list-style: none;
`;

const tone = (plugin: PluginView) =>
  plugin.state === "disabled" ? "red" : isTroubled(plugin) ? "gold" : plugin.state === "enabled" ? "green" : "textDim";

/** 有改动等着重启。 */
const Waiting = styled.div`
  display: flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px var(--gap);
  margin-bottom: var(--gap);
  padding: 4px 4px 4px 12px;
  border: 2px solid ${({ theme }) => theme.color.goldDeep};
  background: ${({ theme }) => theme.color.well};
  ${appear}
  & > span { flex: 1 1 200px; }
`;

const StrayTitle = styled.li`
  margin-top: 4px;
  padding: 8px 12px 4px;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  color: ${({ theme }) => theme.color.textDim};
  font-size: 14px;
  line-height: 18px;
`;

const Row = styled.button`
  ${selection}
  display: flex;
  align-items: center;
  gap: var(--gap);
  width: 100%;
  padding: 4px 12px;
  text-align: left;
`;

/** 状态灯：一个小方块，绿色启用、红色出错停了、金色没装上、灰色停用和待装载。 */
const Lamp = styled.span<{ $tone: ReturnType<typeof tone> }>`
  flex: none;
  width: 10px;
  height: 10px;
  background: ${({ theme, $tone }) => theme.color[$tone]};
  box-shadow: 2px 2px 0 0 rgba(0, 0, 0, 0.6);
`;

const RowText = styled.span`
  flex: 1;
  min-width: 0;
`;

const RowName = styled.span`
  ${truncate}
  display: block;
  line-height: 22px;
  ${textShadow()}
`;

const RowMeta = styled.span<{ $tone: ReturnType<typeof tone> }>`
  ${truncate}
  display: block;
  color: ${({ theme, $tone }) => theme.color[$tone]};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
`;

const pluginKey = (plugin: PluginView) => plugin.source.path;
const strayKey = (file: string) => `stray:${file}`;

type PreviousFilter = { search: string; filter: PluginFilter; id: string; path: string };

export function PluginsPage() {
  const { snapshot, phase } = useServer();
  const host = snapshot?.host;
  const restartServer = useRestart();
  const running = snapshot?.running ?? false;
  const startedAtMs = phase === "running" ? snapshot?.startedAtMs ?? null : null;
  const [view, setView] = useState<PluginsView | null>(null);
  const [recent, setRecent] = useState<Map<string, PluginActivity> | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const timer = useRef(0);
  const panel = host?.kind === "panel";

  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const listRef = useRef<HTMLUListElement>(null);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<PluginFilter>("all");
  const [previousFilter, setPreviousFilter] = useState<PreviousFilter | null>(null);
  const jumping = useRef(false);
  /** 装、停、删带回来的新列表比正在路上的那次读取新。 / An answer to a change beats a read under way. */
  const changes = useRef(0);

  const refresh = () => {
    setView(null);
    setAttempt((value) => value + 1);
  };

  useEffect(() => {
    // A rescan or a new server generation can refer to an entirely different set of files.
    setView(null);
    setPreviousFilter(null);
    setSelected(null);
    setRecent(null);
    if (restarting) return;
    let disposed = false;
    let poll = 0;
    let stale = 0;
    let waiting = false;
    let previous: PluginPoll | null = null;
    const clearWindow = () => {
      previous = null;
      setRecent(null);
    };
    const load = async () => {
      const requestedAt = performance.now();
      const before = changes.current;
      try {
        const result = await listPlugins();
        if (disposed) return;
        if (before !== changes.current) {
          if (running) poll = window.setTimeout(pollAgain, PLUGIN_POLL_MS);
          return;
        }
        window.clearTimeout(stale);
        const next = { startedAtMs, receivedAt: performance.now(), view: result };
        if (result.running && startedAtMs !== null && next.receivedAt - requestedAt < MAX_POLL_GAP_MS) {
          setRecent(pluginActivity(previous, next));
          previous = next;
          // A hanging request or a suspended tab must not leave a stale rate on screen.
          stale = window.setTimeout(clearWindow, MAX_POLL_GAP_MS);
        } else {
          clearWindow();
        }
        setView(result);
        setError(null);
        if (running) poll = window.setTimeout(pollAgain, PLUGIN_POLL_MS);
      } catch (reason) {
        if (!disposed) {
          window.clearTimeout(stale);
          clearWindow();
          setError(errorText(reason));
          setConfirming(false);
          // 网页面板断线时会读失败，接着试，连上以后自己恢复。 / Recover once the panel is back.
          if (running || panel) poll = window.setTimeout(pollAgain, PLUGIN_POLL_MS);
        }
      }
    };
    // 窗口看不见时停下来，回到前台马上读一次。 / Stop polling while out of sight.
    const pollAgain = () => {
      waiting = !attention.getSnapshot().visible;
      if (!waiting) void load();
    };
    const unwatch = attention.subscribe(() => {
      if (waiting) pollAgain();
    });
    setConfirming(false);
    setError(null);
    void load();
    return () => {
      disposed = true;
      unwatch();
      window.clearTimeout(poll);
      window.clearTimeout(stale);
    };
  }, [attempt, running, startedAtMs, restarting, panel]);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const filters = (view?.running ?? running) ? LIVE_FILTERS : SCAN_FILTERS;
  const total = (view?.plugins.length ?? 0) + (view?.strays.length ?? 0);
  const query = search.trim().toLowerCase();
  const active = filters.includes(filter) ? filter : "all";
  const { counts, visible } = useMemo(
    () => pluginResults(view?.plugins ?? [], query, active),
    [view, query, active],
  );
  useEffect(() => {
    if (filter !== active) setFilter(active);
  }, [filter, active]);
  useLayoutEffect(() => {
    if (jumping.current) {
      jumping.current = false;
      const row = listRef.current?.querySelector<HTMLButtonElement>('button[aria-current="true"]');
      row?.focus({ preventScroll: true });
      row?.scrollIntoView({ block: "nearest" });
    } else if (!selected) {
      listRef.current?.scrollTo({ top: 0 });
    }
  }, [query, active, selected]);

  // 放错地方的文件排在最后，只在看全部和看有问题的时候出来。 / Misplaced files come last.
  const strays = useMemo(
    () => (active === "all" || active === "troubled" ? (view?.strays ?? []).filter(({ file }) => file.toLowerCase().includes(query)) : []),
    [view, active, query],
  );
  const stray = strays.find(({ file }) => strayKey(file) === selected) ?? (visible.length ? undefined : strays[0]);
  const current = stray ? undefined : visible.find((plugin) => pluginKey(plugin) === selected) ?? visible[0];
  const waiting = phase === "running" && view?.restartNeeded ? view.plugins.filter(({ pending }) => pending).length : 0;
  const strayHits = view?.strays.filter(({ file }) => file.toLowerCase().includes(query)).length ?? 0;
  const accept = (next: PluginsView) => {
    changes.current += 1;
    setView(next);
  };
  const install = useInstall(view?.plugins ?? [], (next, { id, name, version }) => {
    accept(next);
    const added = next.plugins.find((plugin) => plugin.id === id && (plugin.pending || plugin.version === version));
    applyFilter("", "all");
    if (added) {
      jumping.current = true;
      setSelected(pluginKey(added));
    }
    toastStore.push({
      kind: "success", title: `${name || id} ${version} 装好了`, icon: "plugin",
      body: running ? "重启服务器以后用上。" : "下次开服时用上。",
    });
  });
  const canRestart = phase === "running" && view?.devRestart && !error;

  const applyFilter = (text: string, state: PluginFilter) => {
    setSearch(text);
    setFilter(state);
    setSelected(null);
    setPreviousFilter(null);
  };

  const navigate = (target: PluginView) => {
    if (!visible.includes(target)) {
      if (current) setPreviousFilter({ search, filter: active, id: current.id, path: pluginKey(current) });
      setSearch("");
      setFilter("all");
    }
    jumping.current = true;
    setSelected(pluginKey(target));
  };

  const restoreFilter = () => {
    if (!previousFilter) return;
    const { search, filter, id, path } = previousFilter;
    applyFilter(search, filter);
    if (view?.plugins.some(plugin => plugin.id === id && pluginKey(plugin) === path)) {
      jumping.current = true;
      setSelected(path);
    }
  };

  const changeDirectory = async (reset: boolean) => {
    setChoosing(true);
    try {
      if (await changePluginsDir(reset)) {
        applyFilter("", "all");
        refresh();
      }
    } catch (error) {
      toastStore.push({ kind: "error", title: "更换插件目录失败", body: errorText(error), icon: "folder" });
    } finally {
      setChoosing(false);
    }
  };

  const openDirectory = async () => {
    try {
      await openPluginsDir();
    } catch (error) {
      toastStore.push({ kind: "error", title: "打不开插件目录", body: errorText(error), icon: "folder" });
    }
  };

  // 开发重启要点两下：会断开所有在线玩家（能转服时让他们自动连回）。
  const restart = async () => {
    setConfirming(false);
    setRestarting(true);
    try {
      await devRestart();
      toastStore.push({
        kind: "info",
        title: "开发重启已发出",
        body: "存世界和插件状态、关服、重新装插件，日志里看进度。",
        icon: "plugin",
      });
    } catch (error) {
      toastStore.push({ kind: "error", title: "开发重启没有发出", body: errorText(error), icon: "warning" });
    } finally {
      timer.current = window.setTimeout(() => {
        setRestarting(false);
        setAttempt((value) => value + 1);
      }, 1500);
    }
  };

  return (
    <Page>
      <PanelHeader title="插件" icon="plugin">
        {phase === "stopped" && !error && (
          <Button type="button" $size="small" disabled={!view} onClick={refresh}>重新扫描</Button>
        )}
        {host?.openFolders && <Button type="button" $size="small" onClick={() => void openDirectory()} title={view?.directory}>
          打开插件目录
        </Button>}
        {canRestart && (
          <Button type="button" $size="small" title="重新装载插件，会断开所有玩家" disabled={restarting} onClick={() => setConfirming(true)}>
            {restarting ? "正在重启…" : "开发重启"}
          </Button>
        )}
        <Button type="button" $size="small" $variant="bamboo" disabled={!view || install.picking || !(phase === "running" || phase === "stopped")}
          title="选插件的 zip 包，也可以直接拖进窗口" onClick={install.choose}>
          <Glyph name="plus" />装插件…
        </Button>
      </PanelHeader>
      <Tools>
        <Scan title={view?.directory}>插件目录：{view?.directory ?? "—"}</Scan>
        {panel ? null : phase === "stopped" ? (
          <>
            <Button type="button" $size="small" disabled={choosing} onClick={() => void changeDirectory(false)}>
              选择目录
            </Button>
            <Button type="button" $size="small" disabled={choosing} onClick={() => void changeDirectory(true)}
              title="使用 Bamboo 程序旁的 plugins 文件夹，保留原目录中的文件">
              恢复默认
            </Button>
          </>
        ) : <WhenStopped>停服后可更换目录</WhenStopped>}
      </Tools>
      {error ? (
        <StateMessage icon="warning" title="读取插件列表失败" hint={error}>
          <Button type="button" onClick={refresh}>重新读取</Button>
        </StateMessage>
      ) : !view ? (
        <StateMessage icon="clock" title="正在读取插件列表" hint="读取完成后将自动显示插件状态。" />
      ) : total === 0 ? (
        <StateMessage icon="plugin" title="还没有装插件" hint="把插件的 zip 包拖进来，或者点下面选一个。装之前会先给你看它是什么。">
          <Button type="button" $variant="bamboo" disabled={install.picking} onClick={install.choose}><Glyph name="plus" />装插件…</Button>
        </StateMessage>
      ) : (
        <>
          {view.restartNeeded && phase === "running" && (
            <Waiting role="status">
              <span>{waiting ? `有 ${waiting} 处改动，` : "插件有改动，"}重启服务器以后生效。</span>
              <Button type="button" $size="small" $variant="bamboo" onClick={restartServer.request}><Glyph name="restart" />重启服务器</Button>
            </Waiting>
          )}
          <SearchBar>
            <SearchBox
              label="搜索插件"
              placeholder={view.running ? "名称、ID、作者、版本、命令或权限" : "名称、ID、作者或版本"}
              value={search}
              onChange={text => applyFilter(text, active)}
            />
            <StateBar role="group" aria-label="按插件状态筛选">
              {filters.map(state => (
                <StateButton
                  key={state}
                  type="button"
                  aria-pressed={state === active}
                  title={state === "troubled" ? "没装上的、出错停了的、放错地方的" : FILTER_LABELS[state]}
                  onClick={() => applyFilter(search, active === state ? "all" : state)}
                >
                  {FILTER_LABELS[state]} <span>{counts[state] + (state === "all" || state === "troubled" ? strayHits : 0)}</span>
                </StateButton>
              ))}
            </StateBar>
          </SearchBar>
          {current || stray ? (
            <Columns>
              <List ref={listRef} aria-label="插件列表">
                {visible.map((plugin) => {
                  const key = pluginKey(plugin);
                  const name = nameOf(plugin);
                  const waits = pendingText(plugin);
                  const status = waits ? `${stateSummary(plugin)} · ${waits}` : stateSummary(plugin);
                  return (
                    <li key={key}>
                      <Row
                        type="button"
                        aria-current={plugin === current ? "true" : undefined}
                        title={`${name} · ${plugin.id} · ${status}`}
                        onClick={() => setSelected(key)}
                      >
                        <Lamp $tone={tone(plugin)} />
                        <RowText>
                          <RowName>{name}</RowName>
                          <RowMeta $tone={waits ? "gold" : tone(plugin)}>{status}</RowMeta>
                        </RowText>
                      </Row>
                    </li>
                  );
                })}
                {strays.length > 0 && <StrayTitle>放错地方的文件</StrayTitle>}
                {strays.map(({ file, why }) => (
                  <li key={file}>
                    <Row type="button" aria-current={file === stray?.file ? "true" : undefined} title={`${file} · ${STRAYS[why].short}`}
                      onClick={() => setSelected(strayKey(file))}>
                      <Lamp $tone="gold" />
                      <RowText>
                        <RowName>{file}</RowName>
                        <RowMeta $tone="gold">{STRAYS[why].short}</RowMeta>
                      </RowText>
                    </Row>
                  </li>
                ))}
              </List>
              {stray && <StrayDetail key={stray.file} file={stray.file} told={STRAYS[stray.why]} />}
              {current && <PluginDetail key={pluginKey(current)} plugin={current} plugins={view.plugins} accept={accept}
                running={view.running} recent={recent?.get(pluginKey(current))}>
                {previousFilter && (
                  <Button type="button" $size="small" onClick={restoreFilter}>
                    <Glyph name="undo" />恢复先前筛选
                  </Button>
                )}
                <PluginRelations plugins={view.plugins} current={current} visible={visible} navigate={navigate} />
              </PluginDetail>}
            </Columns>
          ) : (
            <StateMessage icon="plugin" title="没有匹配的插件">
              <Button type="button" onClick={() => applyFilter("", "all")}>清除筛选</Button>
            </StateMessage>
          )}
        </>
      )}
      {install.parts}
      {restartServer.dialog}
      {confirming && canRestart && (
        <ConfirmDialog title="开发重启？" confirm="开发重启"
          onConfirm={() => void restart()} onCancel={() => setConfirming(false)}>
          <p>将保存世界、重启服务器并重新装载插件。当前在线 {snapshot?.players.length} 人，连接会中断。</p>
          <p>仅限开发使用。支持恢复的插件会取回状态，旧库占用的内存要等退出应用才会释放。</p>
        </ConfirmDialog>
      )}
    </Page>
  );
}
