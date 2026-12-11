import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import styled, { css } from "styled-components";

import { devRestart, listPlugins, openPluginsDir, type PluginView, type PluginsView } from "../api/bamboo";
import { Item } from "../art/Pix";
import { Button, Panel, PanelHeader } from "../components/ui";
import { averageAsync, averageCallback, formatNanos, isTroubled, SKIP_REASONS, STATE_LABELS, stateSummary } from "../lib/plugins";
import { useServer } from "../state/ServerContext";
import { errorText, toastStore } from "../state/toastStore";
import { enter, focusRing, textShadow, wellSurface } from "../theme/mixins";

/** 运行时每隔这么久重读一次，回调耗时和禁用状态跟着变。 */
const REFRESH_MS = 2000;

const Page = styled(Panel)`
  flex: 1;
  ${enter(0)}
`;

const Count = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  white-space: nowrap;
`;

const Note = styled.p<{ $scan: boolean }>`
  flex: none;
  margin-bottom: 10px;
  padding: 6px 10px;
  border-left: 4px solid ${({ theme, $scan }) => ($scan ? theme.color.gold : theme.color.greenDeep)};
  background: rgba(0, 0, 0, 0.28);
  color: ${({ theme }) => theme.color.textDim};
  line-height: 22px;
`;

const Columns = styled.div`
  display: grid;
  flex: 1;
  grid-template-columns: minmax(240px, 320px) minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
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

const Row = styled.button<{ $on: boolean; $tone: "red" | "gold" | "textDim" | "green" }>`
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 6px 8px;
  border: 2px solid ${({ $on }) => ($on ? "#ffffff" : "transparent")};
  background: ${({ $on }) => ($on ? "rgba(255, 255, 255, 0.1)" : "none")};
  color: ${({ theme }) => theme.color.text};
  text-align: left;
  ${focusRing}

  &:hover {
    background: rgba(255, 255, 255, 0.08);
  }

  ${({ $tone, theme }) =>
    ($tone === "red" || $tone === "gold") &&
    css`
      box-shadow: inset 4px 0 0 0 ${theme.color[$tone]};
    `}
`;

/** 状态灯：一个小方块，绿色启用、红色禁用、金色跳过、灰色待装载。 */
const Lamp = styled.span<{ $tone: "red" | "gold" | "textDim" | "green" }>`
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
  display: block;
  overflow: hidden;
  line-height: 22px;
  text-overflow: ellipsis;
  white-space: nowrap;
  ${textShadow()}
`;

const RowMeta = styled.span<{ $tone: "red" | "gold" | "textDim" | "green" }>`
  display: block;
  overflow: hidden;
  color: ${({ theme, $tone }) => ($tone === "red" || $tone === "gold" ? theme.color[$tone] : theme.color.textFaint)};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  text-overflow: ellipsis;
  white-space: nowrap;
`;

const Detail = styled.div`
  ${wellSurface}
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
  padding: 14px 16px;
  overflow-y: auto;
`;

const DetailTitle = styled.h3`
  display: flex;
  align-items: baseline;
  gap: 10px;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 30px;
  ${textShadow()}
`;

const Version = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.body};
`;

/** 被跳过、被禁用时的原因框：红色或金色描边，放在详情最上面。 */
const Problem = styled.div<{ $tone: "red" | "gold" }>`
  padding: 8px 12px;
  border: 2px solid ${({ theme, $tone }) => theme.color[$tone]};
  background: ${({ $tone }) => ($tone === "red" ? "rgba(179, 39, 29, 0.22)" : "rgba(200, 144, 28, 0.18)")};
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
  gap: 6px 16px;
  margin: 0;
  line-height: 22px;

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
  padding: 0 6px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: rgba(255, 255, 255, 0.08);
  font-family: inherit;
  line-height: 20px;
`;

const Faint = styled.span`
  color: ${({ theme }) => theme.color.textFaint};
`;

const Empty = styled.div`
  display: flex;
  flex: 1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  color: ${({ theme }) => theme.color.textDim};
  text-align: center;
`;

const Ghost = styled.div`
  margin-bottom: 6px;
  filter: grayscale(1) brightness(0.7);
  opacity: 0.7;
`;

const EmptyTitle = styled.p`
  color: ${({ theme }) => theme.color.text};
  font-size: ${({ theme }) => theme.font.title};
  ${textShadow()}
`;

const Path = styled.code`
  color: ${({ theme }) => theme.color.textFaint};
  font-family: inherit;
  font-size: ${({ theme }) => theme.font.tiny};
  overflow-wrap: anywhere;
`;

function Taglist({ items, empty }: { items: string[]; empty: string }) {
  return items.length === 0 ? (
    <Faint>{empty}</Faint>
  ) : (
    <Tags>
      {items.map((item) => (
        <Tag key={item}>{item}</Tag>
      ))}
    </Tags>
  );
}

function PluginDetail({ plugin, running }: { plugin: PluginView; running: boolean }) {
  const problemTone = plugin.state === "disabled" ? "red" : "gold";
  return (
    <Detail>
      <DetailTitle>
        {plugin.name || plugin.id}
        {plugin.version && <Version>v{plugin.version}</Version>}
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
        <dt>ID</dt>
        <dd>{plugin.id}</dd>
        <dt>状态</dt>
        <dd>{stateSummary(plugin)}</dd>
        <dt>ABI</dt>
        <dd>{plugin.abi || <Faint>-</Faint>}</dd>
        <dt>作者</dt>
        <dd>{plugin.authors.length > 0 ? plugin.authors.join("、") : <Faint>-</Faint>}</dd>
        <dt>来源</dt>
        <dd>
          {plugin.source.kind === "archive" ? "zip 包" : "散装目录"}
          {plugin.source.target && <Faint>（选中 {plugin.source.target}）</Faint>}
          <br />
          <Path>{plugin.source.path}</Path>
        </dd>
        {plugin.state !== "skipped" && (
          <>
            <dt>数据包</dt>
            <dd>{plugin.datapack ? <Path>{plugin.datapack}</Path> : <Faint>没有随附数据包</Faint>}</dd>
          </>
        )}
        {plugin.state !== "ready" && plugin.state !== "skipped" && (
          <>
            <dt>命令</dt>
            <dd>
              <Taglist items={plugin.commands.map((command) => `/${command}`)} empty="没有登记命令" />
            </dd>
            <dt>权限节点</dt>
            <dd>
              <Taglist items={plugin.permissions} empty="没有登记权限节点" />
            </dd>
            <dt>消息通道</dt>
            <dd>
              <Taglist items={plugin.channels} empty="没有登记通道" />
            </dd>
            <dt>回调耗时</dt>
            <dd title="每种回调每 32 次计一次时，按抽到的乘 32 估算；次数是精确的">
              约 {formatNanos(plugin.callbackNanos)}（抽样估算），{plugin.callbackCalls} 次，平均约{" "}
              {averageCallback(plugin)}
            </dd>
            <dt>异步任务</dt>
            <dd title="run_async 提交的任务，在插件工作线程上跑，不占世界线程；耗时同样抽样估算">
              {plugin.asyncCalls === 0 ? (
                <Faint>没有跑过</Faint>
              ) : (
                <>
                  约 {formatNanos(plugin.asyncNanos)}（抽样估算），{plugin.asyncCalls} 次，平均约{" "}
                  {averageAsync(plugin)}
                </>
              )}
            </dd>
          </>
        )}
      </Fields>
      {!running && plugin.state === "ready" && (
        <Faint>服务器启动时会装载它；命令、权限、通道和耗时到时候才有。</Faint>
      )}
    </Detail>
  );
}

const pluginKey = (plugin: PluginView) => plugin.source.path;

export function PluginsPage() {
  const { snapshot } = useServer();
  const running = snapshot?.running ?? false;
  const [view, setView] = useState<PluginsView | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const timer = useRef(0);

  const refresh = useCallback(async () => {
    try {
      setView(await listPlugins());
    } catch (error) {
      toastStore.push({ kind: "error", title: "读不到插件列表", body: errorText(error), icon: "warning" });
    }
  }, []);

  useEffect(() => {
    void refresh();
    if (!running) {
      return;
    }
    const interval = window.setInterval(() => void refresh(), REFRESH_MS);
    return () => window.clearInterval(interval);
  }, [refresh, running]);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const plugins = useMemo(() => view?.plugins ?? [], [view]);
  const troubled = plugins.filter(isTroubled).length;
  const current = plugins.find((plugin) => pluginKey(plugin) === selected) ?? plugins[0];

  const openDirectory = async () => {
    try {
      await openPluginsDir();
    } catch (error) {
      toastStore.push({ kind: "error", title: "打不开插件目录", body: errorText(error), icon: "folder" });
    }
  };

  // 开发重启要点两下：会断开所有在线玩家（能转服时让他们自动连回）。
  const restart = async () => {
    window.clearTimeout(timer.current);
    if (!confirming) {
      setConfirming(true);
      timer.current = window.setTimeout(() => setConfirming(false), 3000);
      return;
    }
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
        void refresh();
      }, 1500);
    }
  };

  return (
    <Page>
      <PanelHeader title="插件" icon="plugin">
        {plugins.length > 0 && (
          <Count>
            {plugins.length} 个{troubled > 0 && `，${troubled} 个有问题`}
          </Count>
        )}
        <Button type="button" $size="small" onClick={() => void openDirectory()} title={view?.directory}>
          打开插件目录
        </Button>
        {view?.running && view.devRestart && (
          <Button
            type="button"
            $size="small"
            $variant={confirming ? "redstone" : "bamboo"}
            disabled={restarting}
            title="存世界和插件状态 → 重启服务器 → 新装的插件拿回状态（只限开发用）"
            onClick={() => void restart()}
          >
            {confirming ? "确认开发重启" : "开发重启"}
          </Button>
        )}
      </PanelHeader>
      <Note $scan={!running}>
        {running
          ? "插件不卸载、不热重载：改了插件要重启服务器才生效。开发时用「开发重启」，插件的状态会带到重启之后（旧库留在内存里，只限开发用）。"
          : "服务器没在运行：下面是 plugins/ 目录里扫描到的内容，只读了清单，没有装载。"}
      </Note>
      {view && plugins.length === 0 ? (
        <Empty>
          <Ghost>
            <Item name="plugin" scale={4} />
          </Ghost>
          <EmptyTitle>plugins/ 目录里还没有插件</EmptyTitle>
          <p>把插件目录或 zip 包放进去，重启服务器后装载。</p>
          <Path>{view.directory}</Path>
        </Empty>
      ) : (
        <Columns>
          <List aria-label="插件列表">
            {plugins.map((plugin) => {
              const key = pluginKey(plugin);
              const rowTone = tone(plugin);
              return (
                <li key={key}>
                  <Row
                    type="button"
                    $on={current !== undefined && pluginKey(current) === key}
                    $tone={rowTone}
                    aria-current={current !== undefined && pluginKey(current) === key ? "true" : undefined}
                    onClick={() => setSelected(key)}
                  >
                    <Lamp $tone={rowTone} title={STATE_LABELS[plugin.state]} />
                    <RowText>
                      <RowName>{plugin.name || plugin.id}</RowName>
                      <RowMeta $tone={rowTone}>
                        {isTroubled(plugin) ? stateSummary(plugin) : `${plugin.id} · v${plugin.version}`}
                      </RowMeta>
                    </RowText>
                  </Row>
                </li>
              );
            })}
          </List>
          {current ? <PluginDetail plugin={current} running={running} /> : <Detail />}
        </Columns>
      )}
    </Page>
  );
}
