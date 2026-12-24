import { useState } from "react";
import styled from "styled-components";

import {
  type BackupInfo, createBackup, deleteBackup, type Job, restoreBackup, revealBackup, verifyBackup,
} from "../../api";
import { Item } from "../../art/Pix";
import { formatAgo, formatBytes, formatPeople, formatWhen } from "../../lib/format";
import { backups } from "../../state/backups";
import { begin, cancel, jobs, runningJob } from "../../state/jobs";
import { useNav } from "../../state/nav";
import { useServer } from "../../state/ServerContext";
import { createStore } from "../../state/store";
import { errorText, toastStore } from "../../state/toastStore";
import { world } from "../../state/world";
import { appear, wellSurface } from "../../theme/mixins";
import { Button, ConfirmDialog, HoldButton, LinkButton, StateMessage } from "../ui";

const Body = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--gap);
  overflow-wrap: anywhere;

  p { color: ${({ theme }) => theme.color.textDim}; }
  p[role="alert"] { color: ${({ theme }) => theme.color.red}; user-select: text; }
`;

const Top = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px var(--gap);
  & > p { flex: 1 1 240px; }
`;

/** 正在备份、恢复：一条经验条，亮的那段只用 `transform` 伸缩。 */
export const Bar = styled.div`
  height: 10px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  overflow: hidden;
  background: rgba(0, 0, 0, 0.6);

  & > i {
    display: block;
    height: 100%;
    background:
      repeating-linear-gradient(90deg, transparent 0 14px, rgba(0, 0, 0, 0.45) 14px 16px),
      linear-gradient(#b8f070 0 2px, #7fe04f 2px 4px, #3f8f27 4px 6px);
    transform-origin: left;
    transition: transform ${({ theme }) => theme.motion.quick}ms linear;
  }
`;

const Rows = styled.ul`
  display: grid;
  gap: 6px;
  margin: 0;
  padding: 0;
  list-style: none;
`;

const Row = styled.li`
  ${wellSurface}
  ${appear}
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px var(--gap);
  padding: 8px var(--gap);

  &:hover { background: ${({ theme }) => theme.color.hover}; }

  & > div { flex: 1 1 180px; min-width: 0; line-height: 1.45; }
  b { font-weight: normal; color: ${({ theme }) => theme.color.text}; }
  small { display: block; color: ${({ theme }) => theme.color.textDim}; font-size: 14px; }
  em { font-style: normal; color: ${({ theme }) => theme.color.gold}; }
  em[data-tone="good"] { color: ${({ theme }) => theme.color.green}; }
  em[data-tone="bad"] { color: ${({ theme }) => theme.color.red}; }
`;

const Buttons = styled.div`
  && { display: flex; flex: 0 1 auto; flex-wrap: wrap; gap: 4px; }
`;

const Steps = styled.ul`
  display: grid;
  gap: 8px;
  margin: 0;
  padding-left: 20px;
  line-height: 1.5;
`;

const PAGE = 20;

/** 哪件校验的是哪份备份，只在这个窗口里记着。 */
const checked = createStore<ReadonlyMap<string, string>>(new Map());

const failed = (title: string, reason: unknown) =>
  toastStore.push({ kind: "error", title, body: errorText(reason), icon: "warning" });

const JOB_TEXT: Record<Job["kind"], string> = { backup: "正在备份", restore: "正在恢复", verify: "正在校验", plugin: "正在装插件" };
const STEP_TEXT: Record<Job["step"], string> = {
  saving: "先把世界存盘", packing: "正在打包", unpacking: "正在解开", checking: "正在逐个检查文件", installing: "正在安装",
};

/** 备份：现在做一份、回到以前、校验、拿走、删掉。总览的「备份」窗口和世界页的「备份」是同一份。 */
export function BackupList() {
  const { value, error } = backups.useAnswer();
  const { phase, settings, snapshot, stop } = useServer();
  const { go } = useNav();
  const info = world.use((view) => view.info);
  const job = jobs.use(runningJob);
  const [shown, setShown] = useState(PAGE);
  const [asked, setAsked] = useState<{ what: "restore" | "delete"; file: BackupInfo } | null>(null);
  const [starting, setStarting] = useState(false);
  // 开着时备份的是正在跑的那个世界，停着时是设置里写的那个：改了名字还没重启时两个不一样。
  const name = info?.source === "running" ? info.name : settings?.levelName;
  const settled = phase === "running" || phase === "stopped";
  const nothing = info?.source === "none";

  const backUp = async () => {
    if (!name) return;
    setStarting(true);
    await begin(createBackup(name)).catch((reason) => failed("没备份成", reason));
    setStarting(false);
  };
  const restore = async (file: BackupInfo) => {
    if (!settings) return;
    setAsked(null);
    if (phase === "running") await stop();
    await begin(restoreBackup(file.name, settings.levelName)).catch((reason) => failed("没有恢复，现在的世界没有动", reason));
  };
  const remove = async (file: BackupInfo) => {
    setAsked(null);
    try {
      await deleteBackup(file.name);
      toastStore.push({ kind: "success", title: "备份删掉了", body: `腾出 ${formatBytes(file.size)}`, icon: "chest" });
      await backups.refresh();
    } catch (reason) {
      failed("没删掉", reason);
    }
  };

  const status = value?.status;
  const plan = !status ? null : status.everyHours
    ? `每 ${status.everyHours} 小时自动备份一次，留最近 ${status.keep} 份${
      status.nextAtMs === null ? "" : status.nextAtMs > Date.now() ? `，下次最早 ${formatWhen(status.nextAtMs)}` : "，有人玩过就会做下一次"}。`
    : "自动备份关着。";
  const tight = status && status.diskFree > 0 && status.worldBytes !== null && status.diskFree < status.worldBytes * 2;
  return (
    <Body>
      <Top>
        <Button type="button" $variant="bamboo" disabled={!name || !settled || nothing || !!job || starting} onClick={() => void backUp()}>
          <Item name="chest" scale={1} />
          {starting ? "请稍等…" : "现在备份"}
        </Button>
        <p>
          {plan}
          {plan && <LinkButton type="button" onClick={() => go("settings")}>去设置里改</LinkButton>}
        </p>
      </Top>
      {job && (
        <div role="status">
          <Top>
            <p>{JOB_TEXT[job.kind]}：{STEP_TEXT[job.step]}{job.progress !== null && ` ${Math.round(job.progress * 100)}%`}。{job.kind === "backup" && "游戏不会停。"}</p>
            <Button type="button" $size="small" onClick={() => void cancel(job).catch((reason) => failed("没停下来", reason))}>取消</Button>
          </Top>
          <Bar aria-hidden><i style={{ transform: `scaleX(${job.progress ?? 0.04})` }} /></Bar>
        </div>
      )}
      {status?.lastError && <p role="alert">自动备份没做成（{formatWhen(status.lastError.atMs)}）：{status.lastError.error.zh}</p>}
      {tight && <p role="alert">世界 {formatBytes(status.worldBytes!)}，磁盘只剩 {formatBytes(status.diskFree)}。备份和恢复可能做不成，删几份旧的腾一腾。</p>}
      {!value && (error
        ? <StateMessage icon="warning" title="备份列表读不出来" hint={errorText(error)}>
            <Button type="button" onClick={() => void backups.refresh()}>重新读取</Button>
          </StateMessage>
        : <p>正在读取备份列表…</p>)}
      {value && value.list.length === 0 && (
        <StateMessage icon="chest" title="还没有备份" hint={nothing ? "开服生成世界以后再来。" : "点上面的「现在备份」，游戏不会停。"} />
      )}
      {value && value.list.length > 0 && (
        <Rows>
          {value.list.slice(0, shown).map((file) => (
            <File key={file.name} file={file} own={name} busy={!!job} settled={settled}
              folders={snapshot?.host.openFolders ?? false} onAsk={(what) => setAsked({ what, file })} />
          ))}
        </Rows>
      )}
      {value && value.list.length > shown && (
        <Button type="button" onClick={() => setShown(shown + PAGE)}>再看更早的 {Math.min(PAGE, value.list.length - shown)} 份</Button>
      )}
      <p>备份里只有世界。插件自己存的东西和服务器设置不在内，要另外留一份。</p>
      {asked?.what === "restore" && settings && (
        <ConfirmDialog title={`回到 ${formatWhen(asked.file.createdAtMs)}？`} onCancel={() => setAsked(null)}
          confirm={<HoldButton $variant="redstone" onDone={() => void restore(asked.file)}>{phase === "running" ? "按住停服并恢复" : "按住恢复"}</HoldButton>}>
          <Steps>
            {phase === "running" && (
              <li>先存盘停服{snapshot?.players.length ? `，在玩的 ${formatPeople(snapshot.players.map((player) => player.name))} 会断开`.replace("人 会", "人会") : ""}。</li>
            )}
            <li>世界「{settings.levelName}」换成那时候的样子，之后盖的、挖的、拿到的都不在里面。</li>
            {asked.file.world !== settings.levelName && <li>这份备份来自另一个世界「{asked.file.world}」，恢复以后它就叫「{settings.levelName}」。</li>}
            <li>现在的世界不删，改名留在服务器目录里。</li>
            <li>插件自己存的不跟着回去，例如余额还是现在的。</li>
            <li>做完不会自己开服，看好了再开。</li>
          </Steps>
        </ConfirmDialog>
      )}
      {asked?.what === "delete" && (
        <ConfirmDialog title="删掉这份备份？" onCancel={() => setAsked(null)}
          confirm={<HoldButton $variant="redstone" onDone={() => void remove(asked.file)}>按住删除</HoldButton>}>
          <p>
            {formatWhen(asked.file.createdAtMs)} 的，{formatBytes(asked.file.size)}。删了就找不回来，现在的世界不受影响。
            {value?.list.length === 1 && "这是最后一份备份。"}
          </p>
        </ConfirmDialog>
      )}
    </Body>
  );
}

function File({ file, own, busy, settled, folders, onAsk }: {
  file: BackupInfo;
  own: string | undefined;
  busy: boolean;
  settled: boolean;
  folders: boolean;
  onAsk: (what: "restore" | "delete") => void;
}) {
  const names = checked.use((map) => map);
  const check = jobs.use((all) => all.findLast((job) => job.kind === "verify" && names.get(job.id) === file.name));
  const when = formatWhen(file.createdAtMs);
  const take = async () => {
    try {
      const { url } = await revealBackup(file.name);
      if (url) window.location.href = url;
      else toastStore.push({ kind: "success", title: "在文件夹里选中了", body: file.name, icon: "folder" });
    } catch (reason) {
      failed("没拿到这份备份", reason);
    }
  };
  const verify = async () => {
    try {
      const job = await begin(verifyBackup(file.name));
      checked.set(new Map(checked.get()).set(job.id, file.name));
    } catch (reason) {
      failed("没校验成", reason);
    }
  };
  return (
    <Row>
      <Item name={file.auto ? "clock" : "chest"} />
      <div>
        <b title={file.name}>{when}</b>{" "}
        {own !== undefined && file.world !== own && <em>另一个世界：{file.world} </em>}
        {check && !check.done && <em>正在校验… </em>}
        {check?.done?.ok && <em data-tone="good">校验过，是好的 </em>}
        {check?.done?.ok === false && <em data-tone="bad">没通过校验{check.done.error && `：${check.done.error.zh}`} </em>}
        <small>{file.auto ? "自动做的" : "手动做的"} · {formatBytes(file.size)} · {formatAgo(file.createdAtMs)}</small>
      </div>
      <Buttons role="group" aria-label={`${when} 的备份`}>
        <Button type="button" $size="small" disabled={busy || !settled} onClick={() => onAsk("restore")}>恢复…</Button>
        <Button type="button" $size="small" disabled={busy} title="把里面的文件都读一遍，看坏没坏" onClick={() => void verify()}>校验</Button>
        <Button type="button" $size="small" onClick={() => void take()}>{folders ? "打开位置" : "下载"}</Button>
        <Button type="button" $size="small" disabled={busy} onClick={() => onAsk("delete")}>删除…</Button>
      </Buttons>
    </Row>
  );
}
