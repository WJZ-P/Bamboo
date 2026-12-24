import { type ReactNode, useState } from "react";
import styled from "styled-components";

import { type PluginsView, type PluginView, removePlugin, setPlugin } from "../../api";
import { Glyph } from "../../art/Pix";
import { copyValue } from "../../lib/copy";
import type { ActivityDelta, PluginActivity } from "../../lib/pluginActivity";
import { pluginRelations } from "../../lib/pluginRelations";
import {
  averageAsync, averageCallback, formatNanos, isSpare, isWanted, nameOf, pendingText, typedCommand,
} from "../../lib/plugins";
import { platform, type STRAYS, troubleOf } from "../../lib/pluginTrouble";
import { told } from "../../lib/told";
import { hasDraft, pluginDrafts } from "../../state/pluginDrafts";
import { useServer } from "../../state/ServerContext";
import { errorText } from "../../state/toastStore";
import { appear, focusRing, springy, textShadow, truncate, wellSurface } from "../../theme/mixins";
import { Button, ConfirmDialog, HoldButton, Switch } from "../ui";
import { Fold } from "./Fold";
import { PluginFiles } from "./PluginFiles";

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

/** 没装上、出错停了时的说明：红色或金色描边，放在详情最上面。 */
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
  ${springy}
  &:hover {
    border-color: ${({ theme }) => theme.color.green};
    color: ${({ theme }) => theme.color.green};
  }
`;

const Faint = styled.span`
  color: ${({ theme }) => theme.color.textFaint};
`;

const Activity = styled(Fold)`
  p { margin-top: 6px; }
`;

const Timing = styled.table`
  margin: 6px 0;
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

/** 折叠里的字小一号，跟着外面走。 */
const Technical = styled(Fields)`
  margin-top: 6px;
`;

const Path = styled.code`
  color: ${({ theme }) => theme.color.textFaint};
  font-family: inherit;
  font-size: ${({ theme }) => theme.font.tiny};
  overflow-wrap: anywhere;
`;

function CopyTag({ label, value }: { label: string; value: string }) {
  const copy = () => copyValue(label, value, { icon: "plugin" });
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

function RecentRow({ label, delta, seconds }: { label: string; delta: ActivityDelta; seconds: number }) {
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>{delta.calls}</td>
      <td>{(delta.calls / seconds).toFixed(1)}</td>
      <td>{delta.estimatedNanos === null ? "—" : formatNanos(delta.estimatedNanos)}</td>
    </tr>
  );
}

function ActivityDetails({ plugin, recent }: { plugin: PluginView; recent?: PluginActivity }) {
  const disabled = plugin.state === "disabled";
  const period = recent ? `${recent.seconds.toFixed(1)} 秒` : "";
  const summary = !recent ? "等待下一次读取"
    : recent.callbacks.calls + recent.background.calls === 0 ? `${period}内无新增调用`
    : `${period}内回调 ${recent.callbacks.calls} 次，后台 ${recent.background.calls} 次`;
  return (
    <Activity>
      <summary>{disabled ? "查看累计活动" : <>最近活动 <span>· {summary}</span></>}</summary>
      {recent && (
        <Timing aria-label="最近活动">
          <thead>
            <tr><th>近 {period}</th><th>新增次数</th><th>次/秒</th><th>耗时（估）</th></tr>
          </thead>
          <tbody>
            <RecentRow label="同步回调" delta={recent.callbacks} seconds={recent.seconds} />
            <RecentRow label="后台任务" delta={recent.background} seconds={recent.seconds} />
          </tbody>
        </Timing>
      )}
      <Timing aria-label="本次装载累计活动">
        <thead>
          <tr><th>装载至今</th><th>总次数</th><th>总耗时（估）</th><th>平均（估）</th></tr>
        </thead>
        <tbody>
          <tr>
            <th scope="row">同步回调</th>
            <td>{plugin.callbackCalls}</td>
            <td>{plugin.callbackNanos > 0 ? formatNanos(plugin.callbackNanos) : "—"}</td>
            <td>{plugin.callbackNanos > 0 ? averageCallback(plugin) : "—"}</td>
          </tr>
          <tr>
            <th scope="row">后台任务</th>
            <td>{plugin.asyncCalls}</td>
            <td>{plugin.asyncNanos > 0 ? formatNanos(plugin.asyncNanos) : "—"}</td>
            <td>{plugin.asyncNanos > 0 ? averageAsync(plugin) : "—"}</td>
          </tr>
        </tbody>
      </Timing>
      <p>
        {!disabled && "最近活动取相邻两次读取的差值。"}
        每类调用每 32 次抽一次计时，耗时为估算值。“—”表示没有对应的计时。后台任务单独统计，耗时不代表服务器掉刻。
      </p>
    </Activity>
  );
}

/** 开关、改配置、删除排一行，窄了就换行。 */
const Controls = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px var(--gap);
  p { color: ${({ theme }) => theme.color.gold}; }
  & > :nth-last-child(2) { margin-left: auto; }
  & > p:only-child { margin: 0; }
`;

const Remedy = styled.div`
  color: ${({ theme }) => theme.color.text};
`;

/** 出了什么事、怎么办，再往下是给作者看的英文原文。 */
function Trouble({ tone, why, fix, original, open }: { tone: "red" | "gold"; why: string; fix: string; original: string | null; open?: boolean }) {
  return (
    <Problem $tone={tone} role="alert">
      <ProblemTitle $tone={tone}>{why}</ProblemTitle>
      <Remedy>{fix}</Remedy>
      {original && (
        <Fold open={open}>
          <summary>给作者看的原文</summary>
          <ProblemDetail>{original}</ProblemDetail>
          <Button type="button" $size="small" onClick={() => void copyValue("原文", original, { icon: "plugin" })}>
            <Glyph name="copy" />复制
          </Button>
        </Fold>
      )}
    </Problem>
  );
}

/** 一刻一共 50 毫秒，一个插件占到这么多就该看看了。 */
const HEAVY_MS = 5;
const costText = (ms: number) =>
  ms < 0.05 ? "每刻不到 0.1 毫秒，不碍事"
    : `每刻 ${ms.toFixed(1)} 毫秒${ms >= HEAVY_MS ? "，有点多。一刻一共 50 毫秒，用完了服务器就会卡" : "，不碍事"}`;

/** 没有它就起不来的那些插件。 / Plugins in use that will not load without this one. */
const leaning = (all: PluginView[], plugin: PluginView) =>
  pluginRelations(all, plugin).dependents
    .filter(({ optional, target }) => !optional && target && target.state !== "skipped" && isWanted(target))
    .map(({ target }) => nameOf(target!));

export function PluginDetail({ plugin, plugins, running, recent, accept, children }: {
  plugin: PluginView;
  plugins: PluginView[];
  running: boolean;
  recent?: PluginActivity;
  /** 改完以后后端给的新列表。 */
  accept: (view: PluginsView) => void;
  children: ReactNode;
}) {
  const { phase } = useServer();
  const [asking, setAsking] = useState<"off" | "remove" | "files" | null>(null);
  const [busy, setBusy] = useState(false);
  const edited = pluginDrafts.use(hasDraft(plugin.id));
  const loaded = plugin.state === "enabled" || plugin.state === "disabled";
  const settled = phase === "running" || phase === "stopped";
  const spare = isSpare(plugin);
  const removing = plugin.pending === "remove";
  const wanted = isWanted(plugin);
  const waiting = pendingText(plugin);
  const trouble = troubleOf(plugin, plugins);
  const need = leaning(plugins, plugin);

  const turn = async (on: boolean) => {
    setAsking(null);
    setBusy(true);
    await told(setPlugin(plugin.id, on).then(accept), on ? "没启用成" : "没停用成");
    setBusy(false);
  };

  return (
    <Detail>
      <DetailTitle>
        <Name title={nameOf(plugin)}>{nameOf(plugin)}</Name>
        {plugin.version && <Version title={plugin.version}>v{plugin.version}</Version>}
      </DetailTitle>
      {plugin.description && <p>{plugin.description}</p>}
      {trouble && <Trouble tone={plugin.state === "disabled" ? "red" : "gold"} {...trouble}
        open={plugin.state === "skipped" && !plugin.facts} />}
      <Controls>
        {!spare && !removing && (
          <Switch checked={wanted} disabled={busy || !settled} label={wanted ? "启用" : "停用"} aria-label={`启用 ${nameOf(plugin)}`}
            onChange={(on) => (!on && need.length ? setAsking("off") : void turn(on))} />
        )}
        {waiting && <p role="status">{waiting}{removing && "。反悔的话，把包再装一次就行。"}</p>}
        {!removing && <>
          {spare ? <span /> : (
            <Button type="button" $size="small" aria-haspopup="dialog" onClick={() => setAsking("files")}>
              {edited ? "改配置（没存）…" : "改配置…"}
            </Button>
          )}
          <Button type="button" $size="small" aria-haspopup="dialog" disabled={busy || !settled} onClick={() => setAsking("remove")}>删除…</Button>
        </>}
      </Controls>
      {children}
      {running && loaded && <ActivityDetails plugin={plugin} recent={recent} />}
      <Fields>
        {loaded && <TagList label="命令" items={plugin.commands.map((root) => typedCommand(plugin.id, root))} copy />}
        {plugin.authors.length > 0 && <><dt>作者</dt><dd>{plugin.authors.join("、")}</dd></>}
        {plugin.state === "enabled" && <><dt>占用</dt><dd>{costText(plugin.msPerTick)}</dd></>}
      </Fields>
      <Fold>
        <summary>给开发者看的 <span>· ID、来源、权限节点</span></summary>
        <Technical>
          {plugin.id && <><dt>ID</dt><dd><CopyTag label="插件 ID" value={plugin.id} /></dd></>}
          {plugin.abi && <><dt>ABI</dt><dd>{plugin.abi}</dd></>}
          <dt>来源</dt>
          <dd>
            {plugin.source.kind === "archive" ? "zip 包" : "散装目录"}
            {plugin.source.target && <Faint>（选中 {plugin.source.target}）</Faint>}
            <br />
            <Path>{plugin.source.path}</Path>
          </dd>
          {plugin.targets.length > 0 && <><dt>做给</dt><dd>{plugin.targets.map(platform).join("、")}</dd></>}
          {plugin.datapack && <><dt>数据包</dt><dd>{plugin.datapack}</dd></>}
          {loaded && (
            <>
              <TagList label="权限节点" items={plugin.permissions} copy />
              <TagList label="消息通道" items={plugin.channels} />
            </>
          )}
        </Technical>
      </Fold>
      {!running && <Faint>没开服，看不到命令和占用，开服后就有。</Faint>}
      {asking === "off" && (
        <ConfirmDialog title={`停用「${nameOf(plugin)}」？`} confirm="停用" onConfirm={() => void turn(false)} onCancel={() => setAsking(null)}>
          <p>{need.join("、")} 要靠它，{running ? "重启后" : "下次开服时"}也会跟着起不来。</p>
        </ConfirmDialog>
      )}
      {asking === "remove" && (
        <RemoveDialog plugin={plugin} running={running} spare={spare} need={need} onClose={() => setAsking(null)}
          onDone={(view) => { setAsking(null); accept(view); }} />
      )}
      {asking === "files" && <PluginFiles plugin={plugin} onClose={() => setAsking(null)} />}
    </Detail>
  );
}

const Removal = styled.div`
  display: grid;
  gap: 12px;
  line-height: 1.5;
  overflow-wrap: anywhere;
  [role="alert"] { color: #8a170d; }
`;

/** 删插件：按住才算，配置和数据留不留自己选，缺省留着。 */
function RemoveDialog({ plugin, running, spare, need, onClose, onDone }: {
  plugin: PluginView;
  running: boolean;
  spare: boolean;
  need: string[];
  onClose: () => void;
  onDone: (view: PluginsView) => void;
}) {
  const [wipe, setWipe] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const remove = async () => {
    setBusy(true);
    setError("");
    try {
      onDone(await removePlugin(plugin.file, !wipe));
    } catch (reason) {
      setError(errorText(reason));
      setBusy(false);
    }
  };
  return (
    <ConfirmDialog title={`删掉「${nameOf(plugin)}」？`} onCancel={() => { if (!busy) onClose(); }}
      confirm={<HoldButton $variant="redstone" disabled={busy} onDone={() => void remove()}>{busy ? "正在删…" : "按住删除"}</HoldButton>}>
      <Removal>
        {spare ? <p>只删「{plugin.file}」这一份。</p> : running && <p>现在在跑的不动，重启服务器以后就没有它了。</p>}
        {need.length > 0 && <p>{need.join("、")} 要靠它，没有它也起不来。</p>}
        {!spare && <div><Switch checked={wipe} disabled={busy} label="配置和数据也一起删" onChange={setWipe} /></div>}
        <p>
          {!spare && (wipe ? "它存在玩家和世界里的东西删不掉，会留在存档里。" : "配置和数据留着，以后装回来还能接着用。")}
          删掉的先挪到插件目录的 .trash 里，30 天后才真的清掉。
        </p>
        {error && <p role="alert">没删掉：{error}</p>}
      </Removal>
    </ConfirmDialog>
  );
}

/** 放错地方的文件：是什么、怎么办。 */
export function StrayDetail({ file, told: { why, fix } }: { file: string; told: (typeof STRAYS)[keyof typeof STRAYS] }) {
  return (
    <Detail>
      <DetailTitle><Name title={file}>{file}</Name></DetailTitle>
      <Trouble tone="gold" why={why} fix={fix} original={null} />
    </Detail>
  );
}
