import styled from "styled-components";

import { linkTo } from "../../app/route";
import { t } from "../../i18n";
import { islands, useQuiet, useWatch } from "../../state/live";
import { metrics } from "../../state/performance";
import { usePhase } from "../../state/server";
import { Link, media, Notice, Stack, Unseen } from "../../ui";
import { move, useHere } from "./address";
import { Crashes } from "./Crashes";
import { Islands } from "./Islands";
import { useIsles } from "./isles";
import { Past } from "./Past";
import { Pie } from "./Pie";
import { Readout } from "./Readout";
import { Report } from "./Report";
import { Seconds } from "./Seconds";

/**
 * 性能：按 F3 看到的那一屏，再加上过去。
 *
 * 地址：`#/perf/<岛的编号>` 展开那个岛；`#/perf?at=<毫秒>` 回到那一刻；`?report=<名字>` 打开一份崩溃报告。
 *
 * Performance: the debug screen, and the past under it. The address can open an island, a moment or
 * a crash report.
 */
const Page = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  align-items: start;
  gap: 18px;
  max-width: 1240px;
  margin: 0 auto;

  & > [data-wide] { grid-column: 1 / -1; }
  /* 三秒多没有新数据：手里的都是旧的。 */
  & > [data-old] { filter: saturate(0.3) brightness(0.8); }

  ${media.narrow} { grid-template-columns: minmax(0, 1fr); }
  ${media.phone} { gap: 12px; }
`;

export default function PerfPage() {
  useWatch("players", "islands");
  const here = useHere();
  const phase = usePhase();
  const quiet = useQuiet();
  const isles = useIsles();
  const budget = islands.use((view) => view.budgetMs);
  const resting = metrics.use((samples) => samples.at(-1)?.tick?.phase);
  const running = phase === "running";
  const still = resting === "emptyPaused" ? t("没人在线，世界歇着", "Nobody is online and the world rests")
    : resting === "frozen" ? t("时间被冻住了，世界停着", "Time is frozen and the world stands still") : null;
  const open = (island: number | null) => move(here, { island });
  const old = quiet ? "" : undefined;
  return (
    <Page>
      <Unseen as="h1">{t("性能", "Performance")}</Unseen>
      {quiet && (
        <Notice tone="bad" data-wide="" action={<Link tone="stone" size="small" icon="scroll" {...linkTo("console")}>{t("去看日志", "Open the log")}</Link>}>
          {t("三秒多没有新数据了，整台服务器都没有响应。下面是最后一次的数", "No news for over three seconds. The whole server is not responding, and these are the last figures")}
        </Notice>
      )}
      <Stack $gap={16} data-old={old} data-wide={running ? undefined : ""}>
        <Readout isles={isles} phase={phase} />
        {running && <Report isles={isles} budget={budget} here={here} still={still} />}
        {running && <Islands isles={isles} opened={here.island} onOpen={open} still={still} />}
      </Stack>
      {running && (
        <Stack $gap={16} data-old={old}>
          <Pie isles={isles} opened={here.island} onOpen={open} still={still} />
          <Seconds budget={budget} />
        </Stack>
      )}
      <Stack $gap={16} data-wide="">
        <Past here={here} />
        <Crashes here={here} />
      </Stack>
    </Page>
  );
}
