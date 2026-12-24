import type { ReactNode } from "react";
import styled from "styled-components";

import { openServerDir, type TimelineEvent } from "../../api";
import { hrefTo } from "../../app/route";
import { formatBytes, formatPeople, t } from "../../i18n";
import { backups } from "../../state/lists";
import { server } from "../../state/server";
import { timelineOf } from "../../state/timeline";
import { world } from "../../state/world";
import { Ago, Button, Dim, Facts, Link, Stack, toast, When, Window } from "../../ui";
import { ReportButton } from "./Report";

type Crash = Extract<TimelineEvent, { kind: "crashed" }>;
/** 单独翻的一份：别的事再多，上次怎么停的也找得到。 / Its own paging, so other events never push it out. */
export const endings = timelineOf("stopped", "crashed");

/** 上次停得不正常时，大事记里对应的那一条；对不上就没有，只说大概。 */
export function useCrash(): Crash | undefined {
  endings.useOpen();
  const problem = server.use((view) => view.snapshot?.problem);
  return endings.use(({ events }) => {
    const last = events[0];
    return problem && last?.kind === "crashed" && Math.abs(last.atMs - problem.atMs) < 120_000 ? last : undefined;
  });
}

type Reason = Crash["reason"];
/** 发生了什么、为什么。 */
const why = (reason: Reason) => ({
  error: t("服务器里有一处出错了，没法接着跑，就自己停了。", "Something in the server failed badly enough that it stopped itself."),
  watchdog: t("有一刻算了太久一直没算完，服务器判定自己卡死，就停了。", "One tick ran for so long that the server took itself for hung and stopped."),
  killed: t("没有出错的记录，是整个程序一下子没了：停电、关机，或者内存不够被系统关掉。", "No error was recorded: the whole program was gone at once. A power cut, a shutdown, or the system closing it for lack of memory."),
  unsaved: t("停服的时候，有一部分世界没写进硬盘，多半是硬盘满了或者写不进去。", "Part of the world could not be written while stopping, most likely because the disk was full or read-only."),
})[reason];

const lost = (reason: Reason) => (reason === "unsaved"
  ? t("没写进去的那部分会变回更早的样子。", "The parts not written are back to an earlier state.")
  : t("最后一次存盘以后的改动可能没了，更早的都在。", "Changes since the last save may be gone. Everything before is there."));

const Steps = styled.ol`
  display: grid;
  gap: 14px;
  counter-reset: step;

  & > li {
    display: grid;
    grid-template-columns: 28px minmax(0, 1fr);
    gap: 8px 10px;
    counter-increment: step;
  }

  & > li::before {
    content: counter(step);
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border: 2px solid #000000;
    background: rgb(0 0 0 / 0.5);
    color: var(--green);
  }

  & > li > div {
    display: grid;
    justify-items: start;
    gap: 8px;
  }
`;
const Step = ({ children }: { children: ReactNode }) => <li><div>{children}</div></li>;

/** 出事以后右边那块：发生了什么、少了什么、下一步一条条照着做。 */
export function WhatHappened() {
  const problem = server.use((view) => view.snapshot?.problem);
  const folders = server.use((view) => view.snapshot?.host.openFolders);
  const crash = useCrash();
  const { value } = backups.useAnswer();
  const size = world.use((view) => view.info?.size);
  if (!problem) return null;
  const reason = crash?.reason ?? ({ failed: "error", killed: "killed", unsaved: "unsaved" } as const)[problem.kind];
  // 停之前的那一份才有用。 / Only backups from before it help.
  const before = value?.list.find((each) => each.createdAtMs < problem.atMs);
  const free = size?.diskFree ?? value?.status.diskFree;
  const full = free !== undefined && free > 0 && free < 2 * 1024 ** 3;
  const roomy = Boolean(free) && !full;
  return (
    <Window title={t("上次是怎么停的", "How it stopped")}>
      <Stack $gap={16}>
        <p>{why(reason)}</p>
        <Facts
          items={[
            [reason === "killed" ? t("最后活着", "Last alive") : t("什么时候", "When"), <span key="when"><When at={problem.atMs} />{t("，", ", ")}<Ago at={problem.atMs} /></span>],
            crash && [t("当时在玩", "Playing then"), crash.online.length ? formatPeople(crash.online) : t("没有人", "Nobody")],
            [t("世界", "World"), lost(reason)],
            free !== undefined && free > 0 && (full || reason === "unsaved") && [t("硬盘还剩", "Disk left"), formatBytes(free)],
          ]}
        />
        <h3>{t("接下来", "What to do")}</h3>
        <Steps>
          {(reason === "unsaved" || full) && (
            <Step>
              {roomy
                ? <p>{t("硬盘还有地方，那就看看服务器目录是不是只读、盘是不是拔掉过。", "The disk has room, so check that the server directory is not read-only and the drive was not unplugged.")}</p>
                : <>
                  <p>{t("先腾出硬盘空间，不然还会存不进去。旧备份通常最占地方。", "Free some disk space first, or saving fails again. Old backups usually take the most.")}</p>
                  <Link tone="stone" size="small" icon="chest" href={hrefTo("world", "backups")}>{t("清理旧备份", "Clean up old backups")}</Link>
                </>}
              {folders && <Button size="small" icon="folder" onClick={() => void openServerDir().catch(toast.bad)}>{t("打开服务器目录", "Open the server directory")}</Button>}
            </Step>
          )}
          <Step>
            <p>{reason === "killed"
              ? t("直接重新开服。要是隔一阵又没了，多半是内存不够，关掉别的程序再试。", "Start it again. If it keeps vanishing, memory is the likely reason: close other programs.")
              : t("点「重新开服」，多半就好了。", 'Press "Start again". Most of the time that is all.')}</p>
          </Step>
          {(reason === "error" || reason === "watchdog") && (
            <Step>
              <p>{t("又停了的话，看看报告里写着停在哪。提到了插件，就先关掉那个插件。", "If it stops again, see where the report says it failed. If it names a plugin, turn that plugin off.")}</p>
              {crash?.report ? <ReportButton name={crash.report} /> : <Link tone="stone" size="small" icon="terminal" href={hrefTo("console")}>{t("看日志", "See the log")}</Link>}
              <Link href={hrefTo("plugins")}>{t("去插件页", "Go to the plugins")}</Link>
            </Step>
          )}
          <Step>
            <p>{before
              ? <>{t("进去发现世界不对劲，就换回停之前的备份，最近的一份是 ", "If the world looks wrong, go back to a backup from before. The latest is from ")}<When at={before.createdAtMs} />{t("。", ".")}</>
              : t("进去看看世界对不对。没有停之前的备份，开好以后先备份一次。", "Check that the world looks right. There is no backup from before, so make one once it runs.")}</p>
            {before && <Link tone="stone" size="small" icon="chest" href={hrefTo("world", "backups")}>{t("去恢复备份", "Restore a backup")}</Link>}
          </Step>
        </Steps>
        <Dim>{t("开起来以后这块就收走，大事记里还查得到。", "This goes away once it runs. The timeline keeps it.")}</Dim>
      </Stack>
    </Window>
  );
}
