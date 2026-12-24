import { useMemo, useState } from "react";
import styled from "styled-components";

import { type BackupInfo, createBackup, deleteBackup, type Job, restoreBackup, revealBackup, verifyBackup } from "../../api";
import { hrefTo } from "../../app/route";
import { errorText, formatBytes, formatPeople, formatWhen, t } from "../../i18n";
import { begin, jobs, runningJob } from "../../state/jobs";
import { backups } from "../../state/lists";
import { players } from "../../state/players";
import { server, start, stop, usePhase } from "../../state/server";
import { settings } from "../../state/settings";
import { timelineOf } from "../../state/timeline";
import { createStore } from "../../state/store";
import { world } from "../../state/world";
import { Ago, Button, ConfirmDialog, copyText, Dim, Empty, Icon, Line, Link, media, MenuButton, Notice, Skeleton, Stack, Tag, toast, useNow, When } from "../../ui";
import { told } from "./words";

const List = styled.ul`
  display: grid;
  gap: 4px;
`;

const Save = styled.li`
  display: flex;
  gap: 8px 14px;
  align-items: center;
  min-height: 72px;
  padding: 8px 10px;
  border: 2px solid transparent;
  background: rgb(0 0 0 / 0.34);

  ${media.mouse} {
    &:hover {
      border-color: var(--edge);
      background: rgb(255 255 255 / 0.12);
    }
  }

  &[data-asked] {
    border-color: var(--gold);
  }

  & > div {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & > nav {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    gap: 8px;
  }

  ${media.phone} {
    flex-wrap: wrap;
    & > div {
      flex: 1 1 calc(100% - 60px);
    }
    & > nav {
      width: 100%;
    }
    & > nav > :first-child {
      flex: 1;
    }
  }
`;

const PAGE = 20;
/** 恢复完的那句话留这么久。 */
const RECENT_MS = 3 * 24 * 3600_000;

/** 哪件核对的是哪份备份。只在这个窗口里记着。 */
const checked = createStore<ReadonlyMap<string, string>>(new Map());
const restored = timelineOf("restored");

type Asked = { what: "restore" | "delete"; file: BackupInfo };

/** 备份像存档列表那样排：什么时候的、多大、谁做的，能回去、能拿走、能删。 / Backups, listed like saves. */
export function Backups() {
  const { value, error } = backups.useAnswer();
  const phase = usePhase();
  const info = world.use((view) => view.info);
  const saved = settings.use((view) => view.saved);
  const job = jobs.use(runningJob);
  const folders = server.use((view) => view.snapshot?.host.openFolders ?? false);
  const [shown, setShown] = useState(PAGE);
  const [asked, setAsked] = useState<Asked | null>(null);
  const [starting, setStarting] = useState(false);
  // 开着时备份的是正在跑的那个世界，停着时是设置里写的那个：改了名字还没重启时两个不一样。
  // The running world when up, the configured one when stopped; they differ after a rename.
  const name = info?.source === "running" ? info.name : saved?.levelName;
  const busy = job !== undefined;
  const settled = phase === "running" || phase === "stopped";
  const nothing = info?.source === "none";

  const backUp = async () => {
    if (!name) return;
    setStarting(true);
    await told(begin(createBackup(name)), t("没备份成", "The backup failed"));
    setStarting(false);
  };
  return (
    <Stack>
      <Restored />
      <Line>
        <Button
          tone="bamboo"
          icon="chest"
          disabled={!name || !settled || nothing || (busy && job.kind !== "backup")}
          busy={job?.kind === "backup" ? (job.progress ?? true) : starting}
          hint={nothing ? t("还没有世界，没有东西可以备份", "There is no world to back up yet") : undefined}
          onClick={() => void backUp()}
        >
          {job?.kind === "backup" ? t("正在备份", "Backing up") : t("现在备份", "Back up now")}
        </Button>
        {value && <Schedule everyHours={value.status.everyHours} keep={value.status.keep} nextAtMs={value.status.nextAtMs} />}
      </Line>
      {value?.status.lastError && (
        <Notice tone="bad">
          {t(<>自动备份没做成（<When at={value.status.lastError.atMs} />）：{t(value.status.lastError.error)}</>, <>A backup failed (<When at={value.status.lastError.atMs} />): {t(value.status.lastError.error)}</>)}
        </Notice>
      )}
      {value && <Room worldBytes={value.status.worldBytes} diskFree={value.status.diskFree} />}
      {!value && Boolean(error) && (
        <Empty bad title={t("备份列表读不出来", "The backups cannot be listed")} note={errorText(error)}>
          <Button size="small" icon="restart" onClick={() => void backups.refresh()}>{t("再试一次", "Try again")}</Button>
        </Empty>
      )}
      {!value && !error && <Skeleton rows={5} rowHeight={76} />}
      {value && !value.list.length && (
        <Empty icon="chest" title={t("还没有备份", "No backups yet")} note={nothing ? t("开服生成世界以后再来。", "Come back once there is a world.") : t("点上面那个，游戏不会停。", "Press the button above; the game goes on meanwhile.")} />
      )}
      {value && value.list.length > 0 && (
        <List>
          {value.list.slice(0, shown).map((file) => (
            <File
              key={file.name}
              file={file}
              own={name}
              busy={busy}
              settled={settled}
              folders={folders}
              chosen={asked?.file.name === file.name}
              onAsk={(what) => setAsked({ what, file })}
            />
          ))}
        </List>
      )}
      {value && value.list.length > shown && (
        <Button wide onClick={() => setShown(shown + PAGE)}>{t(`再看 ${Math.min(PAGE, value.list.length - shown)} 份更早的`, `Show ${Math.min(PAGE, value.list.length - shown)} older ones`)}</Button>
      )}
      <Dim>{t("备份只装世界。插件自己存的东西（余额账本、领地、配置）和服务器设置不在里面，要另外留一份。", "Backups hold the world only. What plugins keep themselves (balances, claims, their settings) and the server settings are not in them; copy those separately.")}</Dim>
      {asked?.what === "restore" && <RestoreDialog file={asked.file} onClose={() => setAsked(null)} />}
      {asked?.what === "delete" && <DeleteDialog file={asked.file} last={value?.list.length === 1} onClose={() => setAsked(null)} />}
    </Stack>
  );
}

function Schedule({ everyHours, keep, nextAtMs }: { everyHours: number; keep: number; nextAtMs: number | null }) {
  const now = useNow();
  const link = <Link href={hrefTo("settings", "backup")}>{everyHours ? t("改", "Change") : t("打开", "Turn on")}</Link>;
  if (!everyHours) return <Dim>{t("自动备份关着。", "Automatic backups are off. ")}{link}</Dim>;
  return (
    <Dim>
      {t(`每 ${everyHours} 小时一次，留最近 ${keep} 份`, `Every ${everyHours} h, keeping the latest ${keep}`)}
      {nextAtMs !== null && (nextAtMs > now
        ? t(`，下次最早 ${formatWhen(nextAtMs, now)}`, `, next from ${formatWhen(nextAtMs, now)}`)
        : t("，有人玩过就会做下一次", ", next once someone has played"))}
      {t("。", ". ")}{link}
    </Dim>
  );
}

function Room({ worldBytes, diskFree }: { worldBytes: number | null; diskFree: number }) {
  // 恢复时旧世界还留着，要放得下两份。 / A restore keeps the old world, so room for another is needed.
  const tight = diskFree > 0 && worldBytes !== null && diskFree < worldBytes * 2;
  const text = [
    worldBytes !== null && t(`世界 ${formatBytes(worldBytes)}`, `World ${formatBytes(worldBytes)}`),
    diskFree > 0 && t(`磁盘还剩 ${formatBytes(diskFree)}`, `${formatBytes(diskFree)} free on disk`),
  ].filter(Boolean).join(t("，", ", "));
  if (!text) return null;
  if (!tight) return <Dim>{text}</Dim>;
  return <Notice tone="wait" icon="warning">{text}{t("。地方不多了，备份和恢复可能做不成，删几份旧的腾一腾。", ". That is not much: backups and restores may fail. Delete a few old ones.")}</Notice>;
}

const outcome = (all: readonly Job[], names: ReadonlyMap<string, string>, name: string) =>
  all.findLast((job) => job.kind === "verify" && names.get(job.id) === name);

function File({ file, own, busy, settled, folders, chosen, onAsk }: {
  file: BackupInfo;
  own: string | undefined;
  busy: boolean;
  settled: boolean;
  folders: boolean;
  chosen: boolean;
  onAsk: (what: Asked["what"]) => void;
}) {
  const names = checked.use((map) => map);
  const check = jobs.use((all) => outcome(all, names, file.name));
  const when = formatWhen(file.createdAtMs);
  const take = async () => {
    try {
      const { url } = await revealBackup(file.name);
      if (url) window.location.href = url;
      else toast({ title: t("在文件夹里选中了", "Selected in its folder"), text: file.name, icon: "folder" });
    } catch (error) {
      toast.bad({ title: t("没拿到这份备份", "Could not hand over the backup"), text: errorText(error) });
    }
  };
  const verify = async () => {
    try {
      const job = await begin(verifyBackup(file.name));
      checked.set(new Map(checked.get()).set(job.id, file.name));
    } catch (error) {
      toast.bad({ title: t("没核对成", "The check did not run"), text: errorText(error) });
    }
  };
  return (
    <Save data-asked={chosen ? "" : undefined} aria-label={t(`${when} 的备份`, `Backup from ${when}`)}>
      <Icon name={file.auto ? "clock" : "chest"} />
      <div>
        <When at={file.createdAtMs} />{" "}
        {own !== undefined && file.world !== own && <Tag>{t(`另一个世界：${file.world}`, `Another world: ${file.world}`)}</Tag>}{" "}
        {check && !check.done && <Tag>{t("正在核对", "Checking")}</Tag>}
        {check?.done?.ok && <Tag tone="good">{t("核对过，是好的", "Checked, it is fine")}</Tag>}
        {check?.done?.ok === false && <Tag tone="bad">{t("没通过核对", "Failed the check")}</Tag>}
        <br />
        <Dim>{file.auto ? t("自动做的", "Automatic") : t("手动做的", "By hand")}{t("，", ", ")}{formatBytes(file.size)}{t("，", ", ")}<Ago at={file.createdAtMs} /></Dim>
      </div>
      <nav aria-label={t(`${when} 的备份能做什么`, `Actions for the backup from ${when}`)}>
        <Button size="small" tone="redstone" icon="undo" disabled={busy || !settled} onClick={() => onAsk("restore")}>{t("回到这时…", "Go back…")}</Button>
        <MenuButton
          size="small"
          aria-label={t(`${when} 的备份，更多`, `More for the backup from ${when}`)}
          menuLabel={t("更多", "More")}
          items={[
            { label: folders ? t("在文件夹里看", "Show in its folder") : t("下载", "Download"), icon: folders ? "folder" : "save", note: folders ? undefined : t("断了浏览器能接着下", "The browser can resume it"), onClick: () => void take() },
            { label: t("核对", "Check"), icon: "check", note: t("把里面的文件都读一遍，看坏没坏", "Reads every file in it to see whether it is intact"), disabled: busy, onClick: () => void verify() },
            { label: t("复制文件名", "Copy the file name"), icon: "copy", onClick: () => void copyText(file.name, t("文件名复制好了", "File name copied")) },
            { label: t("删除…", "Delete…"), icon: "trash", danger: true, disabled: busy, onClick: () => onAsk("delete") },
          ]}
        >
          {t("更多", "More")}
        </MenuButton>
      </nav>
    </Save>
  );
}

/** 恢复收不回来那么容易，所以把会发生什么一条条写清楚，再按住。开着服时替人先停。 */
function RestoreDialog({ file, onClose }: { file: BackupInfo; onClose: () => void }) {
  const phase = usePhase();
  const list = players.use((view) => view.list);
  const saved = settings.use((view) => view.saved);
  const running = phase === "running";
  const target = saved?.levelName;
  const other = target !== undefined && file.world !== target;
  const names = list.map(({ name }) => name);
  const run = async () => {
    // 弹窗里写的是这个名字，后端对不上就不动。 / The backend refuses if the name no longer matches.
    if (!target) throw new Error(t("设置读不出来，不知道该换哪个世界。先去设置页修好。", "The settings cannot be read, so there is no telling which world to replace. Fix them first."));
    if (server.get().snapshot?.state === "running") await stop();
    await begin(restoreBackup(file.name, target));
  };
  return (
    <ConfirmDialog
      danger
      width={560}
      title={t(`回到 ${formatWhen(file.createdAtMs)}？`, `Go back to ${formatWhen(file.createdAtMs)}?`)}
      confirm={running ? t("按住停服并恢复", "Hold to stop and restore") : t("按住恢复", "Hold to restore")}
      blocked={!running && phase !== "stopped"}
      onConfirm={run}
      onClose={onClose}
    >
      <Steps>
        {running && (
          <li>
            {t("先存盘停服", "The world is saved and the server stops")}
            {names.length ? t(`，在玩的 ${formatPeople(names)} 会断开。`, `, which disconnects ${formatPeople(names)}.`) : t("，现在没人在玩。", ". Nobody is playing.")}
          </li>
        )}
        <li>{t(<>世界「{target}」换成那时候的样子，之后盖的、挖的、拿到的都不在里面。</>, <>The world "{target}" becomes what it was then. Anything built, mined or earned since is not in it.</>)}</li>
        {other && <li>{t(<>这份备份来自另一个世界「{file.world}」，恢复以后它就叫「{target}」。</>, <>This backup is of another world, "{file.world}". It will be called "{target}" from then on.</>)}</li>}
        <li>{t(<>现在的世界不删，改名留在服务器目录里，叫「{target}-before-restore-日期」。</>, <>The current world is kept in the server folder under a new name, "{target}-before-restore-date".</>)}</li>
        <li>{t("插件自己存的不跟着回去：余额账本还是现在的，可能和世界里的东西对不上。", "What plugins store does not go back: balances stay as they are now and may no longer match the world.")}</li>
        <li>{t("做完不会自己开服，看好了再开。", "The server stays stopped afterwards, so you can start it when ready.")}</li>
      </Steps>
    </ConfirmDialog>
  );
}

const Steps = styled.ul`
  display: grid;
  gap: 8px;

  & > li {
    position: relative;
    padding-left: 20px;
  }

  & > li::before {
    content: "";
    position: absolute;
    top: 8px;
    left: 0;
    width: 8px;
    height: 8px;
    background: currentColor;
  }
`;

function DeleteDialog({ file, last, onClose }: { file: BackupInfo; last: boolean; onClose: () => void }) {
  return (
    <ConfirmDialog
      danger
      title={t("删掉这份备份？", "Delete this backup?")}
      note={t(
        `${formatWhen(file.createdAtMs)} 的，${formatBytes(file.size)}。删了就找不回来，现在的世界不受影响。${last ? "这是最后一份备份。" : ""}`,
        `From ${formatWhen(file.createdAtMs)}, ${formatBytes(file.size)}. It cannot be brought back. The current world is not touched.${last ? " This is the last backup there is." : ""}`,
      )}
      confirm={t("按住删除", "Hold to delete")}
      onConfirm={async () => {
        await deleteBackup(file.name);
        toast({ title: t("删掉了", "Deleted"), text: t(`腾出 ${formatBytes(file.size)}`, `${formatBytes(file.size)} freed`), icon: "chest" });
        await backups.refresh();
      }}
      onClose={onClose}
    />
  );
}

/** 恢复完以后：旧世界在哪、怎么换回去、现在能开服了。 / After a restore: where the old world is and what comes next. */
function Restored() {
  restored.useOpen();
  const event = restored.use((view) => view.events[0]);
  const phase = usePhase();
  const now = useNow();
  const broken = world.use((view) => view.error !== null);
  const [busy, setBusy] = useState(false);
  const recent = useMemo(() => event !== undefined && now - event.atMs < RECENT_MS, [event, now]);
  if (!event || event.kind !== "restored" || !recent) return null;
  const { keptAs } = event;
  return (
    <Notice
      icon="chest"
      action={phase === "stopped" && !broken && (
        <Button size="small" icon="play" busy={busy} onClick={async () => {
          setBusy(true);
          await told(start(), t("没开起来", "It did not start"));
          setBusy(false);
        }}>{t("开服", "Start")}</Button>
      )}
    >
      {t(<><When at={event.atMs} /> 恢复过一次。</>, <>A backup was restored (<When at={event.atMs} />). </>)}
      {keptAs && t(
        <>原来的世界留在服务器目录的「{keptAs}」，确认用不着了再自己删。想换回去，停服后在设置里把世界名字改成它。</>,
        <>The world from before is kept in the server folder as "{keptAs}"; delete it yourself once you are sure. To switch back, stop the server and set the world name to it.</>,
      )}
      {" "}
      {keptAs && <Button tone="link" onClick={() => void copyText(keptAs, t("名字复制好了", "Name copied"))}>{t("复制名字", "Copy the name")}</Button>}
    </Notice>
  );
}
