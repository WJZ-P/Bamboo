import { useEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { isPanel } from "../api/panel";
import { changePluginsDir, devRestart, listPlugins, openPluginsDir, type PluginView, type PluginsView } from "../api/bamboo";
import { Glyph } from "../art/Pix";
import { Button, Modal, Panel, PanelHeader, SearchBox, StateMessage } from "../components/ui";
import { copyText } from "../lib/format";
import {
  averageAsync, averageCallback, commandText, FILTER_LABELS, formatNanos, isTroubled,
  type PluginFilter, pluginResults, SKIP_REASONS, STATE_LABELS, stateSummary,
} from "../lib/plugins";
import { useServer } from "../state/ServerContext";
import { errorText, toastStore } from "../state/toastStore";
import { appear, enter, focusRing, selection, textShadow, truncate, wellSurface } from "../theme/mixins";

/** 运行时每隔这么久重读一次，回调耗时和禁用状态跟着变。 */
const REFRESH_MS = 2000;
const LIVE_FILTERS: PluginFilter[] = ["all", "enabled", "disabled", "skipped", "troubled"];
const SCAN_FILTERS: PluginFilter[] = ["all", "ready", "skipped"];

const Page = styled(Panel)`
  flex: 1;
  ${enter(0)}
`;

const Count = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  white-space: nowrap;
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
  &:hover { background: ${({ theme }) => theme.color.hover}; }
  &[aria-pressed="true"] {
    background: ${({ theme }) => theme.color.bamboo.face};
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
    &:has(ul > li:only-child) { grid-template-rows: auto minmax(0, 1fr); }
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
  plugin.state === "disabled" ? "red" : plugin.state === "skipped" ? "gold" : plugin.state === "ready" ? "textDim" : "green";

const Row = styled.button`
  ${selection}
  display: flex;
  align-items: center;
  gap: var(--gap);
  width: 100%;
  padding: 4px 12px;
  text-align: left;
`;

/** 状态灯：一个小方块，绿色启用、红色禁用、金色跳过、灰色待装载。 */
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

const Detail = styled.div`
  ${wellSurface}
  display: flex;
  flex-direction: column;
  gap: var(--gap);
  min-width: 0;
  padding: var(--inset);
  overflow-y: auto;
  overflow-wrap: anywhere;
  user-select: text;
  ${appear}

  & > * {
    flex: none;
  }
`;

const DetailTitle = styled.h3`
  display: flex;
  align-items: baseline;
  gap: var(--gap);
  font-size: ${({ theme }) => theme.font.title};
  line-height: 30px;
  ${textShadow()}
`;

const Name = styled.span`
  ${truncate}
`;

const Version = styled.span`
  ${truncate}
  max-width: 40%;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.body};
`;

/** 被跳过、被禁用时的原因框：红色或金色描边，放在详情最上面。 */
const Problem = styled.div<{ $tone: "red" | "gold" }>`
  padding: 8px 12px;
  border: 2px solid ${({ theme, $tone }) => theme.color[$tone]};
  background: ${({ theme, $tone }) => theme.light
    ? ($tone === "red" ? "#ffefea" : "#fff5da")
    : ($tone === "red" ? "rgba(179, 39, 29, 0.22)" : "rgba(200, 144, 28, 0.18)")};
  line-height: 22px;
`;

const ProblemTitle = styled.div<{ $tone: "red" | "gold" }>`
  color: ${({ theme, $tone }) => theme.color[$tone]};
  ${textShadow()}
`;

const ProblemDetail = styled.code`
  display: block;
  color: ${({ theme }) => theme.color.text};
  font-family: inherit;
  overflow-wrap: anywhere;
`;

const Fields = styled.dl`
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: 8px var(--inset);
  margin: 0;
  line-height: var(--row);

  dt {
    color: ${({ theme }) => theme.color.textFaint};
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
`;

const Tags = styled.span`
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
`;

const Tag = styled.code`
  min-width: 0;
  padding: 0 6px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: rgba(255, 255, 255, 0.08);
  font-family: inherit;
  line-height: 20px;
`;

const CopyValue = styled.button`
  display: inline-flex;
  max-width: 100%;
  align-items: center;
  gap: 8px;
  padding: 3px 8px;
  min-height: 32px;
  border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  background: ${({ theme }) => theme.color.field};
  color: ${({ theme }) => theme.color.text};
  text-align: left;
  cursor: copy;
  span { min-width: 0; overflow-wrap: anywhere; }
  svg { color: ${({ theme }) => theme.color.textDim}; }
  ${focusRing}
  &:hover {
    border-color: ${({ theme }) => theme.color.green};
    color: ${({ theme }) => theme.color.green};
  }
`;

const Faint = styled.span`
  color: ${({ theme }) => theme.color.textFaint};
`;

const Timing = styled.table`
  width: 100%;
  border-spacing: 0;
  text-align: right;
  font-variant-numeric: tabular-nums;

  th, td {
    padding: 4px 8px;
    border-top: 2px solid ${({ theme }) => theme.color.rule};
  }

  th {
    color: ${({ theme }) => theme.color.textDim};
    font-weight: normal;
  }

  tr > :first-child {
    padding-left: 0;
    text-align: left;
  }
  @media (max-width: 600px) {
    font-size: 14px;
    th, td { padding-inline: 4px; }
  }
`;

const Confirmation = styled.div`
  display: flex;
  flex-direction: column;
  gap: var(--inset);

  h2 { font-size: ${({ theme }) => theme.font.title}; }

  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--gap);
  }
`;

const Path = styled.code`
  color: ${({ theme }) => theme.color.textFaint};
  font-family: inherit;
  font-size: ${({ theme }) => theme.font.tiny};
  overflow-wrap: anywhere;
`;

function CopyTag({ label, value }: { label: string; value: string }) {
  const copy = async () => {
    const ok = await copyText(value);
    toastStore.push(ok
      ? { kind: "success", title: `${label}已复制`, body: value, icon: "plugin" }
      : { kind: "error", title: "复制失败", body: "请检查剪贴板权限。", icon: "warning" });
  };
  return (
    <CopyValue type="button" title={`复制${label}：${value}`} aria-label={`复制${label}：${value}`} onClick={() => void copy()}>
      <span>{value}</span><Glyph name="copy" />
    </CopyValue>
  );
}

function TagList({ label, items, copy = false }: { label: string; items: string[]; copy?: boolean }) {
  if (items.length === 0) return null;
  return (
    <>
      <dt>{label}</dt>
      <dd>
        <Tags>{items.map(item => copy
          ? <CopyTag key={item} label={label} value={item} />
          : <Tag key={item}>{item}</Tag>)}</Tags>
      </dd>
    </>
  );
}

function PluginDetail({ plugin, running }: { plugin: PluginView; running: boolean }) {
  const problemTone = plugin.state === "disabled" ? "red" : "gold";
  const loaded = plugin.state === "enabled" || plugin.state === "disabled";
  return (
    <Detail>
      <DetailTitle>
        <Name title={plugin.name || plugin.id}>{plugin.name || plugin.id}</Name>
        {plugin.version && <Version title={plugin.version}>v{plugin.version}</Version>}
      </DetailTitle>
      {isTroubled(plugin) && (
        <Problem $tone={problemTone} role="alert">
          <ProblemTitle $tone={problemTone}>
            {plugin.state === "disabled"
              ? "回调出错，插件已被禁用，它的监听和命令都不再执行。修好后重启服务器。"
              : `没有装载：${plugin.reason ? SKIP_REASONS[plugin.reason] : "原因未知"}`}
          </ProblemTitle>
          {plugin.detail && <ProblemDetail>{plugin.detail}</ProblemDetail>}
        </Problem>
      )}
      {plugin.description && <p>{plugin.description}</p>}
      <Fields>
        <dt>ID</dt><dd><CopyTag label="插件 ID" value={plugin.id} /></dd>
        {loaded && <TagList label="命令" items={plugin.commands.map(commandText)} copy />}
        {plugin.abi && <><dt>ABI</dt><dd>{plugin.abi}</dd></>}
        {plugin.authors.length > 0 && <><dt>作者</dt><dd>{plugin.authors.join("、")}</dd></>}
        <dt>来源</dt>
        <dd>
          {plugin.source.kind === "archive" ? "zip 包" : "散装目录"}
          {plugin.source.target && <Faint>（选中 {plugin.source.target}）</Faint>}
          <br />
          <Path>{plugin.source.path}</Path>
        </dd>
        {plugin.datapack && <><dt>数据包</dt><dd>{plugin.datapack}</dd></>}
        {loaded && (
          <>
            <TagList label="权限节点" items={plugin.permissions} />
            <TagList label="消息通道" items={plugin.channels} />
          </>
        )}
      </Fields>
      <Faint>{running ? "修改插件后需重启服务器。" : "当前仅扫描清单。启动后可查看已注册的命令、权限节点和消息通道。"}</Faint>
      {loaded && (
        <Timing title="次数为实测值，耗时按每 32 次抽样一次估算">
          <thead>
            <tr><th>性能采样</th><th>次数</th><th>总耗时（估算）</th><th>平均耗时（估算）</th></tr>
          </thead>
          <tbody>
            <tr>
              <td>回调</td>
              <td>{plugin.callbackCalls}</td>
              <td>{formatNanos(plugin.callbackNanos)}</td>
              <td>{averageCallback(plugin)}</td>
            </tr>
            {plugin.asyncCalls > 0 && (
              <tr>
                <td>异步任务</td>
                <td>{plugin.asyncCalls}</td>
                <td>{formatNanos(plugin.asyncNanos)}</td>
                <td>{averageAsync(plugin)}</td>
              </tr>
            )}
          </tbody>
        </Timing>
      )}
    </Detail>
  );
}

const pluginKey = (plugin: PluginView) => plugin.source.path;

export function PluginsPage() {
  const { snapshot, phase } = useServer();
  const running = snapshot?.running ?? false;
  const [view, setView] = useState<PluginsView | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const timer = useRef(0);

  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const listRef = useRef<HTMLUListElement>(null);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<PluginFilter>("all");

  const refresh = () => {
    setView(null);
    setAttempt((value) => value + 1);
  };

  useEffect(() => {
    let disposed = false;
    let poll = 0;
    const load = async () => {
      try {
        const result = await listPlugins();
        if (disposed) return;
        setView(result);
        setError(null);
        if (running) poll = window.setTimeout(load, REFRESH_MS);
      } catch (reason) {
        if (!disposed) {
          setError(errorText(reason));
          setConfirming(false);
        }
      }
    };
    setConfirming(false);
    setError(null);
    void load();
    return () => {
      disposed = true;
      window.clearTimeout(poll);
    };
  }, [attempt, running]);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const filters = (view?.running ?? running) ? LIVE_FILTERS : SCAN_FILTERS;
  const total = view?.plugins.length ?? 0;
  const query = search.trim().toLowerCase();
  const active = filters.includes(filter) ? filter : "all";
  const { counts, visible } = useMemo(
    () => pluginResults(view?.plugins ?? [], query, active),
    [view, query, active],
  );
  useEffect(() => {
    if (filter !== active) setFilter(active);
    listRef.current?.scrollTo({ top: 0 });
    setSelected(null);
  }, [query, filter, active]);

  const current = visible.find((plugin) => pluginKey(plugin) === selected) ?? visible[0];
  const canRestart = phase === "running" && view?.devRestart && !error;

  const changeDirectory = async (reset: boolean) => {
    setChoosing(true);
    try {
      if (await changePluginsDir(reset)) {
        setSearch("");
        setFilter("all");
        setSelected(null);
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
        {view && !error && total > 0 && (
          <Count>{query || active !== "all" ? `匹配 ${visible.length} / ${total} 个` : `共 ${total} 个`}</Count>
        )}
        {phase === "stopped" && !error && (
          <Button type="button" $size="small" disabled={!view} onClick={refresh}>重新扫描</Button>
        )}
        {!isPanel && <Button type="button" $size="small" onClick={() => void openDirectory()} title={view?.directory}>
          打开插件目录
        </Button>}
        {canRestart && (
          <Button type="button" $size="small" $variant="bamboo" disabled={restarting} onClick={() => setConfirming(true)}>
            {restarting ? "正在重启…" : "开发重启"}
          </Button>
        )}
      </PanelHeader>
      <Tools>
        <Scan title={view?.directory}>插件目录：{view?.directory ?? "—"}</Scan>
        {isPanel ? null : phase === "stopped" ? (
          <>
            <Button type="button" $size="small" disabled={choosing} onClick={() => void changeDirectory(false)}>
              选择目录
            </Button>
            <Button type="button" $size="small" disabled={choosing} onClick={() => void changeDirectory(true)}
              title="使用 Bamboo 程序旁的 plugins 文件夹，保留原目录中的文件">
              恢复默认
            </Button>
          </>
        ) : <span>停服后可更换目录</span>}
      </Tools>
      {error ? (
        <StateMessage icon="warning" title="读取插件列表失败" hint={error}>
          <Button type="button" onClick={refresh}>重新读取</Button>
        </StateMessage>
      ) : !view ? (
        <StateMessage icon="clock" title="正在读取插件列表" hint="读取完成后将自动显示插件状态。" />
      ) : total === 0 ? (
        <StateMessage
          icon="plugin"
          title={running ? "本次启动没有装载插件" : "插件目录为空"}
          hint="将插件文件夹或 zip 包放入上方目录，下次启动时装载。"
        />
      ) : (
        <>
          <SearchBar>
            <SearchBox
              label="搜索插件"
              placeholder={view.running ? "名称、ID、作者、版本、命令或权限" : "名称、ID、作者或版本"}
              value={search}
              onChange={setSearch}
            />
            <StateBar role="group" aria-label="按插件状态筛选">
              {filters.map(state => (
                <StateButton
                  key={state}
                  type="button"
                  aria-pressed={state === active}
                  title={state === "troubled" ? "只看已禁用或已跳过的插件" : FILTER_LABELS[state]}
                  onClick={() => setFilter(active === state ? "all" : state)}
                >
                  {FILTER_LABELS[state]} <span>{counts[state]}</span>
                </StateButton>
              ))}
            </StateBar>
          </SearchBar>
          {current ? (
            <Columns>
              <List ref={listRef} aria-label="插件列表">
                {visible.map((plugin) => {
                  const key = pluginKey(plugin);
                  const name = plugin.name || plugin.id;
                  const status = stateSummary(plugin);
                  return (
                    <li key={key}>
                      <Row
                        type="button"
                        aria-current={plugin === current ? "true" : undefined}
                        title={`${name} · ${plugin.id} · ${status}`}
                        onClick={() => setSelected(key)}
                      >
                        <Lamp $tone={tone(plugin)} title={STATE_LABELS[plugin.state]} />
                        <RowText>
                          <RowName>{name}</RowName>
                          <RowMeta $tone={tone(plugin)}>{status}</RowMeta>
                        </RowText>
                      </Row>
                    </li>
                  );
                })}
              </List>
              <PluginDetail key={pluginKey(current)} plugin={current} running={view.running} />
            </Columns>
          ) : (
            <StateMessage icon="plugin" title="没有匹配的插件">
              <Button type="button" onClick={() => {
                setSearch("");
                setFilter("all");
              }}>清除筛选</Button>
            </StateMessage>
          )}
        </>
      )}
      {confirming && canRestart && (
        <Modal labelledBy="restart-title" onClose={() => setConfirming(false)}>
          <Confirmation>
            <h2 id="restart-title">确认开发重启？</h2>
            <p>将保存世界、重启服务器并重新装载插件。当前在线 {snapshot?.players.length} 人，连接会中断。</p>
            <p>仅限开发使用。支持恢复的插件会取回状态，旧库占用的内存要等退出应用才会释放。</p>
            <footer>
              <Button type="button" onClick={() => setConfirming(false)}>取消</Button>
              <Button type="button" $variant="redstone" onClick={() => void restart()}>确认重启</Button>
            </footer>
          </Confirmation>
        </Modal>
      )}
    </Page>
  );
}
