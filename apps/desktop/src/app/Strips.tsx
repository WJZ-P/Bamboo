import { useSyncExternalStore } from "react";
import styled from "styled-components";

import type { Job } from "../api";
import { link } from "../api/panel";
import { t } from "../i18n";
import { cancel, jobs, runningJob } from "../state/jobs";
import { settings } from "../state/settings";
import { BossBar, Button, Link, media, Notice, toast } from "../ui";
import { hrefTo, usePage } from "./route";

const Box = styled.div`
  position: relative;
  z-index: 4;
  display: grid;
  gap: 8px;
  justify-items: center;

  & > * {
    width: min(760px, 100% - 24px);
    margin-top: 12px;
  }

  & > [data-boss] {
    width: min(484px, 100% - 24px);
  }

  ${media.phone} {
    & > * {
      width: calc(100% - 16px);
      margin-top: 8px;
    }
  }
`;

const titleOf = (job: Job) => ({
  backup: t("正在备份", "Backing up"),
  restore: t("正在恢复备份", "Restoring a backup"),
  verify: t("正在核对备份", "Checking a backup"),
  plugin: t("正在装插件", "Installing a plugin"),
})[job.kind];

const stepOf = (job: Job) => ({
  saving: t("先把世界存好", "Saving the world first"),
  packing: t("在打包", "Packing"),
  unpacking: t("在解开", "Unpacking"),
  checking: t("一个个文件在对", "Going through the files"),
  installing: t("在放进去", "Putting it in place"),
})[job.step];

function Task() {
  const job = jobs.use(runningJob);
  if (!job) return null;
  return (
    <div data-boss>
      <BossBar
        title={titleOf(job)}
        value={job.progress}
        note={stepOf(job)}
        onCancel={job.kind === "plugin" ? undefined : () => void cancel(job).catch(toast.bad)}
      />
    </div>
  );
}

/** 顶栏底下的几条：断线、设置坏了、后台的事做到哪了。没事时什么都没有。 / Nothing shows when all is well. */
export function Strips() {
  const connected = useSyncExternalStore(link.subscribe, link.getSnapshot);
  const error = settings.use((view) => view.error);
  const damaged = settings.use((view) => view.damaged);
  const page = usePage();
  return (
    <Box>
      {!connected && (
        <Notice tone="bad" action={<Button size="small" onClick={link.retry}>{t("马上再试", "Try now")}</Button>}>
          {t("和面板断开了，正在重连。下面是断开前的样子，按了也没用。", "The connection to the panel is lost and being restored. What you see is from before.")}
        </Notice>
      )}
      {connected && Boolean(error) && page !== "settings" && (
        <Notice
          tone="bad"
          action={<Link tone="stone" size="small" href={hrefTo("settings")}>{t("去看看", "Take a look")}</Link>}
        >
          {damaged.length
            ? t(`设置文件写坏了，读不出来：${damaged.join("、")}。修好以前开不了服。`, `The settings files are damaged: ${damaged.join(", ")}. The server cannot start until they are fixed.`)
            : t("设置读不出来，暂时开不了服。", "The settings cannot be read, so the server cannot start for now.")}
        </Notice>
      )}
      <Task />
    </Box>
  );
}
