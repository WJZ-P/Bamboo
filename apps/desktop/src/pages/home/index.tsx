import { type ReactNode, useEffect, useState } from "react";
import styled from "styled-components";

import { askForce, askRestart, backUpNow, canBackUp, cancelRestart, restartLater, restartNow, stopNow, whoLeaves } from "../../app/power";
import { hrefTo, useRoute } from "../../app/route";
import { serverName } from "../../app/serverName";
import { errorText, formatMs, formatSpan, formatWhen, n, t } from "../../i18n";
import { jobs, runningJob } from "../../state/jobs";
import { backups } from "../../state/lists";
import { useQuiet } from "../../state/live";
import { lag } from "../../state/performance";
import { players } from "../../state/players";
import { readServer, server, usePhase } from "../../state/server";
import { settings } from "../../state/settings";
import { timeline } from "../../state/timeline";
import { world } from "../../state/world";
import { Ago, Button, ConfirmDialog, copyText, HoldButton, Line, Link, media, Notice, Sign, Since, Stack, Unseen, useNow, writeClipboard } from "../../ui";
import { HowToJoinButton, useAddresses } from "./address";
import { AllEvents, Lately } from "./Events";
import { FirstPath, FirstSteps } from "./First";
import { launch, startServer } from "./launch";
import { Logo } from "./Logo";
import { People } from "./People";
import { endings, useCrash, WhatHappened } from "./Trouble";
import { actor, byWhom, lagWords } from "./words";

const Page = styled.div`
  display: grid;
  grid-template: "main side" auto "lately side" 1fr / minmax(0, 1fr) 340px;
  gap: 24px 28px;
  align-items: start;
  max-width: 1240px;
  margin: 0 auto;

  /* 出事了，右边要说的话多。 */
  &[data-trouble] {
    grid-template-columns: minmax(0, 1fr) 440px;
  }

  & > [data-area="main"] { grid-area: main; min-width: 0; }
  & > [data-area="side"] { grid-area: side; min-width: 0; }
  & > [data-area="lately"] { grid-area: lately; min-width: 0; max-width: 760px; }

  ${media.narrow} {
    &,
    &[data-trouble] {
      grid-template: "main" auto "side" auto "lately" auto / minmax(0, 1fr);
      gap: 18px;
    }
    & > [data-area="lately"] { max-width: none; }
  }
`;

const Buttons = styled(Line)`
  gap: 14px;

  ${media.phone} {
    gap: 12px 10px;
    & > button, & > a {
      flex: 1 1 auto;
    }
  }
`;

const Small = styled.p`
  color: #ffffff;
  overflow-wrap: anywhere;
`;

/** 到了某一步以后过了多久还没走：等得比平时久才说。 */
function useLonger(ms: number) {
  const [late, setLate] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setLate(true), ms);
    return () => window.clearTimeout(timer);
  }, [ms]);
  return late;
}

// ---------------------------------------------------------------- 告示牌

/** 开着的时候：一句话说现在怎么样，点一下复制地址。 */
function OpenSign({ name }: { name: string }) {
  const count = players.use((view) => view.list.length);
  const slow = lag.use((report) => report?.now);
  const planned = server.use((view) => view.snapshot?.restartPlanned);
  const quiet = useQuiet();
  const addresses = useAddresses();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1600);
    return () => window.clearTimeout(timer);
  }, [copied]);
  const people = count ? t(`${count} 个人在玩`, `${n(count, "player")} on`) : t("还没人来", "nobody here yet");
  const status = quiet ? t("好几秒没有反应了", "No response for several seconds")
    : slow ? (slow.place.kind === "area" ? t(`有一处有点卡，${people}`, `One area is slow, ${people}`) : t(`整台都有点卡，${people}`, `All of it is slow, ${people}`))
    : planned ? t(`等没人了就重启，${people}`, `Restarts once empty, ${people}`)
    : t(`一切正常，${people}`, `All is well, ${people}`);
  const give = addresses?.give;
  if (!give) {
    return (
      <Sign
        tone={quiet ? "bad" : "plain"}
        title={name}
        lines={[status, addresses?.alone ? t("只有这台电脑能进来", "Only this computer can join") : addresses?.proxied ? t("要从代理的地址进来", "Join through the proxy's address") : addresses && t(`端口 ${addresses.port}`, `Port ${addresses.port}`)]}
      />
    );
  }
  return (
    <Sign
      tone={quiet ? "bad" : "plain"}
      title={name}
      lines={[status, give, copied ? t("复制好了，发给朋友吧", "Copied. Send it to your friends") : addresses.far ? t("点一下复制地址", "Press to copy the address") : t("点一下复制，同一个 Wi-Fi 能进", "Press to copy. Same Wi-Fi only")]}
      label={t("复制地址", "Copies the address")}
      onClick={() => void writeClipboard(give).then((done) => (done ? setCopied(true) : copyText(give, "")))}
    />
  );
}

/** 平常没开着：上次什么时候关的、谁关的。 */
function ClosedSign({ name }: { name: string }) {
  endings.useOpen();
  const last = endings.use(({ events }) => events[0]);
  const now = useNow();
  return (
    <Sign
      title={name}
      lines={[
        t("打烊了，现在进不来", "Closed. Nobody can join"),
        last?.kind === "stopped" && t(`${formatWhen(last.atMs, now)} 停的，世界存好了`, `Stopped ${formatWhen(last.atMs, now)}, world saved`),
        last?.kind === "stopped" && t(`${actor(last.by)}停的，开了 ${formatSpan(last.ranMs)}`, `Stopped by ${byWhom(last.by)}, after ${formatSpan(last.ranMs)}`),
      ]}
    />
  );
}

function CrashSign() {
  const problem = server.use((view) => view.snapshot!.problem!);
  const crash = useCrash();
  const now = useNow();
  const title = crash?.reason === "watchdog" ? t("卡死停了", "It hung and stopped") : {
    failed: t("出错停了", "It stopped with an error"), killed: t("突然没了", "It was gone at once"), unsaved: t("没存完就停了", "Not everything was saved"),
  }[problem.kind];
  return (
    <Sign
      tone="bad"
      title={title}
      lines={[
        t(`${formatWhen(problem.atMs, now)}，到现在 ${formatSpan(now - problem.atMs)}`, `${formatWhen(problem.atMs, now)}, ${formatSpan(now - problem.atMs)} ago`),
        t("现在没开着，谁也进不来", "It is off, so nobody can join"),
      ]}
    />
  );
}

/** 正在开。比平时久了就说一声，告诉他去哪看。 */
function StartingSign({ again }: { again: boolean }) {
  const usual = timeline.use(({ events }) => {
    const last = events.find((event) => event.kind === "started");
    return last?.kind === "started" ? last.tookMs : null;
  });
  const late = useLonger(Math.max(15_000, (usual ?? 0) * 3));
  return (
    <>
      <Sign
        title={again ? t("正在重启", "Restarting") : t("正在开服", "Starting")}
        lines={[
          again ? t("世界先存好，再开回来", "Saving the world, then right back") : t("在准备世界", "Getting the world ready"),
          usual !== null && t(`上次用了 ${formatMs(usual)}`, `Last time it took ${formatMs(usual)}`),
        ]}
      />
      {late && <Notice tone="wait" icon="clock" action={<Link tone="stone" size="small" href={hrefTo("console")}>{t("看日志", "See the log")}</Link>}>{t("比平时久。日志里写着正在做什么。", "This is taking longer than usual. The log says what it is doing.")}</Notice>}
    </>
  );
}

function StoppingSign() {
  const late = useLonger(8000);
  return (
    <>
      <Sign title={t("正在停服", "Stopping")} lines={[t("在存世界，存好就停", "Saving the world, then it stops"), t("先别关电脑", "Keep the computer on")]} />
      {late && (
        <Notice tone="wait" icon="clock" action={<Button size="small" onClick={() => void askForce()}>{t("不等了…", "Stop waiting…")}</Button>}>
          {t("世界大的时候要存一会儿，再等等。", "A big world takes a while to save. Give it a moment.")}
        </Notice>
      )}
    </>
  );
}

// ---------------------------------------------------------------- 按钮

function RestartButton() {
  const count = players.use((view) => view.list.length);
  const [asking, setAsking] = useState(false);
  return (
    <>
      {/* 没人在玩就不用问，重启不丢东西。 / Nobody to disturb, nothing to lose. */}
      <Button size="big" onClick={() => (count ? setAsking(true) : void restartNow())}>{t("重启", "Restart")}</Button>
      {asking && (
        <ConfirmDialog
          title={t("现在重启？", "Restart now?")}
          note={t(`世界会先存好，一会儿就开回来。${whoLeaves()}`, `The world is saved first and the server comes right back. ${whoLeaves()}`)}
          confirm={t("现在重启", "Restart now")}
          onConfirm={() => void restartNow()}
          onClose={() => setAsking(false)}
          extra={<Button onClick={() => { setAsking(false); void restartLater(); }}>{t("没人了再重启", "Once it is empty")}</Button>}
        />
      )}
    </>
  );
}

function BackupButton() {
  const job = jobs.use(runningJob);
  const [asked, setAsked] = useState(false);
  const backing = job?.kind === "backup";
  return (
    <Button
      size="big"
      tone="plank"
      busy={backing ? (job.progress ?? true) : asked}
      disabled={Boolean(job) && !backing}
      hint={{ title: t("现在备份", "Back up now"), lore: t("游戏不停，玩家不受影响", "The game goes on undisturbed") }}
      onClick={() => {
        setAsked(true);
        void backUpNow().finally(() => setAsked(false));
      }}
    >
      {backing ? t("正在备份", "Backing up") : t("现在备份", "Back up now")}
    </Button>
  );
}

/** 按钮底下一行：开了多久，上次备份什么时候。 */
function Footnote() {
  const started = server.use((view) => view.snapshot?.startedAtMs);
  const { value } = backups.useAnswer();
  const last = value?.status.last;
  return (
    <Small>
      {started != null && <>{t("开了 ", "Up for ")}<Since at={started} />{value && t("，", ", ")}</>}
      {value && <Link href={hrefTo("world", "backups")}>{last ? <>{t("上次备份是 ", started != null ? "last backup " : "Last backup ")}<Ago at={last.createdAtMs} /></> : t("还没备份过", started != null ? "no backups yet" : "No backups yet")}</Link>}
    </Small>
  );
}

// ---------------------------------------------------------------- 要人留意的

/** 有事才出现的几条，每条都带着下一步。 / Each only shows when it matters, with what to do next. */
function Heeds({ running }: { running: boolean }) {
  const slow = lag.use((report) => report?.now);
  const planned = server.use((view) => view.snapshot?.restartPlanned);
  const waiting = server.use((view) => view.snapshot?.waiting.length ?? 0);
  const unsaved = settings.useUnsaved();
  const failed = launch.use((view) => view.failed);
  const { value } = backups.useAnswer();
  const backupError = value?.status.lastError;
  const words = running && slow ? lagWords(slow) : null;
  const list: ReactNode[] = [
    !running && failed && (
      <Notice
        key="failed"
        tone="bad"
        action={
          <>
            <Link tone="stone" size="small" href={hrefTo("settings", "network", "port")}>{t("换个端口", "Use another port")}</Link>
            <Link tone="stone" size="small" href={hrefTo("console")}>{t("看日志", "See the log")}</Link>
          </>
        }
      >
        {t("没开起来。", "It did not start.")} {failed}
      </Notice>
    ),
    words && (
      <Notice key="lag" tone="wait" icon="clock" action={<Link tone="stone" size="small" href={hrefTo("perf")}>{t("看怎么办", "What to do")}</Link>}>
        {t(`${words.place}有点卡：${words.cause}。`, `Lag in ${words.place}: ${words.cause}.`)}
      </Notice>
    ),
    running && planned && (
      <Notice key="planned" icon="restart" action={<Button size="small" onClick={() => void cancelRestart()}>{t("不重启了", "Cancel it")}</Button>}>
        {t("最后一个人走了就重启。", "It restarts when the last player leaves.")}
      </Notice>
    ),
    running && waiting > 0 && !planned && (
      <Notice key="waiting" icon="gear" action={<Button size="small" onClick={() => void askRestart()}>{t("重启…", "Restart…")}</Button>}>
        {t(`${waiting} 项设置要重启才用上。`, `${n(waiting, "setting")} will only be used after a restart.`)}{" "}
        <Link href={hrefTo("settings")}>{t("看看是哪些", "See which")}</Link>
      </Notice>
    ),
    unsaved > 0 && (
      <Notice key="unsaved" icon="gear" action={<Link tone="stone" size="small" href={hrefTo("settings", "changes")}>{t("去看看", "Take a look")}</Link>}>
        {t(`${unsaved} 项设置改了还没保存，开服用的是原来的。`, `${n(unsaved, "setting")} edited but not saved. The server uses the old values.`)}
      </Notice>
    ),
    backupError && (
      <Notice key="backup" tone="bad" action={<Link tone="stone" size="small" href={hrefTo("world", "backups")}>{t("去看看", "Take a look")}</Link>}>
        {t("上次备份没做成：", "The last backup failed: ")}{t(backupError.error)}{t("，", ", ")}<Ago at={backupError.atMs} />
      </Notice>
    ),
  ].filter(Boolean);
  return list.length > 0 && <Stack $gap={8}>{list}</Stack>;
}

// ---------------------------------------------------------------- 整页

/** 开着、关着、出了事、第一次，各是一套告示牌加按钮。 */
function Overview() {
  const phase = usePhase();
  const trouble = server.use((view) => view.error);
  const problem = server.use((view) => view.snapshot?.problem);
  const game = server.use((view) => view.snapshot?.gameVersion);
  const name = serverName(settings.use((view) => view.saved?.motd));
  const damaged = settings.use((view) => view.error !== null);
  const source = world.use((view) => view.info?.source);
  const unreadable = world.use((view) => view.error);
  const { busy } = launch.use((view) => view);
  const [retrying, setRetrying] = useState(false);

  if (!phase) {
    return (
      <Page>
        <div data-area="main">
          <Logo splash={t("稍等！", "One moment!")} />
          {trouble ? (
            <>
              <Sign tone="bad" title={t("看不到服务器", "Cannot see the server")} lines={[errorText(trouble)]} />
              <Button size="big" busy={retrying} onClick={() => { setRetrying(true); void readServer().finally(() => setRetrying(false)); }}>{t("再试一次", "Try again")}</Button>
            </>
          ) : <Sign title="Bamboo" lines={[t("正在看服务器怎么样了", "Looking at the server")]} />}
        </div>
      </Page>
    );
  }
  const stopped = phase === "stopped";
  // 还不知道有没有世界时先不画，免得闪一下「第一次」。 / Wait to know, or the wrong scene flashes.
  if (stopped && !damaged && !problem && !source && !unreadable) {
    return <Page><div data-area="main"><Logo splash={t("稍等！", "One moment!")} /></div></Page>;
  }
  if (stopped && !damaged && !problem && source === "none") {
    return (
      <Page>
        <div data-area="main"><Logo splash={t("你好！", "Hello!")} /><FirstSteps /></div>
        <div data-area="side"><FirstPath /></div>
      </Page>
    );
  }

  const start = (label: string) => (
    <Button size="big" tone="bamboo" icon="play" busy={busy} onClick={() => void startServer()}>{label}</Button>
  );
  const backup = canBackUp() && <BackupButton />;
  let sign: ReactNode;
  let buttons: ReactNode;
  let splash = t("晚安！", "Good night!");
  if (phase === "running") {
    splash = `MC ${game}!`;
    sign = <OpenSign name={name} />;
    buttons = <><HoldButton size="big" icon="stop" onDone={stopNow}>{t("按住停止服务器", "Hold to stop the server")}</HoldButton><RestartButton />{backup}</>;
  } else if (phase === "starting" || phase === "restarting") {
    splash = t("马上！", "Nearly!");
    sign = <StartingSign key={phase} again={phase === "restarting"} />;
    buttons = <Button size="big" tone="bamboo" busy>{phase === "starting" ? t("正在开服", "Starting") : t("正在重启", "Restarting")}</Button>;
  } else if (phase === "stopping") {
    sign = <StoppingSign />;
    buttons = <Button size="big" busy>{t("正在存世界", "Saving the world")}</Button>;
  } else if (damaged) {
    splash = t("哎呀！", "Oops!");
    sign = <Sign tone="bad" title={t("设置文件坏了", "Damaged settings")} lines={[t("读不出来，先修好才能开服", "They must be fixed before it can start"), t("世界和备份都没事", "The world and backups are fine")]} />;
    buttons = <Link size="big" tone="bamboo" icon="gear" href={hrefTo("settings")}>{t("去修", "Fix them")}</Link>;
  } else if (unreadable) {
    splash = t("哎呀！", "Oops!");
    sign = <Sign tone="bad" title={t("存档读不出来", "Unreadable world")} lines={[t("先别开服，从备份恢复", "Do not start it. Restore a backup")]} />;
    buttons = (
      <>
        <Link size="big" tone="bamboo" icon="chest" href={hrefTo("world", "backups")}>{t("从备份恢复", "Restore a backup")}</Link>
        <HoldButton size="big" busy={busy} onDone={startServer}>{t("按住，照样开服", "Hold to start anyway")}</HoldButton>
      </>
    );
  } else if (problem) {
    splash = t("哎呀！", "Oops!");
    sign = <CrashSign />;
    buttons = <>{start(t("重新开服", "Start again"))}{backup}</>;
  } else {
    sign = <ClosedSign name={name} />;
    buttons = <>{start(t("启动服务器", "Start the server"))}{backup}</>;
  }
  const crashed = stopped && Boolean(problem) && !damaged && !unreadable;
  return (
    <Page data-trouble={crashed ? "" : undefined}>
      <div data-area="main">
        <Logo splash={splash} />
        {sign}
        <Stack $gap={16}>
          <Buttons>{buttons}</Buttons>
          {stopped && unreadable && !damaged ? <Notice tone="bad">{errorText(unreadable)}</Notice> : null}
          <Line $gap={18}>
            {(phase === "running" || stopped) && <Footnote />}
            {(phase === "running" || (stopped && !damaged)) && <HowToJoinButton />}
          </Line>
          <Heeds running={phase === "running"} />
        </Stack>
      </div>
      <div data-area="side">{crashed ? <WhatHappened /> : <People />}</div>
      <div data-area="lately"><Lately /></div>
    </Page>
  );
}

/**
 * 总览。`#/home/events` 是全部大事记，`#/home/first/<第几步>` 是第一次开服走到哪了。
 * The overview, the whole timeline, and the first start.
 */
export default function HomePage() {
  const { rest } = useRoute();
  if (rest[0] === "events") return <AllEvents />;
  return (
    <>
      <Unseen as="h1">{t("总览", "Overview")}</Unseen>
      <Overview />
    </>
  );
}
