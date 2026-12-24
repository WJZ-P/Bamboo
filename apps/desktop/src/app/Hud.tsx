import { useRef } from "react";
import styled, { keyframes } from "styled-components";

import { formatBytes, formatPercent, formatTenth, L, t } from "../i18n";
import { lag, metrics } from "../state/performance";
import { players } from "../state/players";
import { server, useRunning } from "../state/server";
import { settings } from "../state/settings";
import { bob, clickSound, Count, Food, Hearts, Icon, type IconName, media, tip, XpBar } from "../ui";
import { linkTo, type PageId, PAGES, usePage } from "./route";

export const PLACES: Record<PageId, { name: ReturnType<typeof L>; icon: IconName }> = {
  home: { name: L("总览", "Overview"), icon: "grass" },
  players: { name: L("玩家", "Players"), icon: "head" },
  world: { name: L("世界", "World"), icon: "map" },
  perf: { name: L("性能", "Performance"), icon: "clock" },
  console: { name: L("控制台", "Console"), icon: "terminal" },
  plugins: { name: L("插件", "Plugins"), icon: "plugin" },
  settings: { name: L("设置", "Settings"), icon: "gear" },
};

const Bottom = styled.footer`
  position: relative;
  z-index: 5;
  justify-self: center;
  width: min(484px, 100% - 16px);
  padding-bottom: max(14px, env(safe-area-inset-bottom));

  /* 横着拿的手机：矮，留给正文。 / A phone on its side has no height to spare. */
  @media (max-height: 480px) {
    padding-bottom: max(6px, env(safe-area-inset-bottom));
  }
`;

const Vitals = styled.div`
  display: flex;
  justify-content: space-between;
  margin-bottom: 6px;
`;

const Level = styled.div`
  position: relative;
  display: flex;

  & > [data-outline] {
    position: absolute;
    bottom: 8px;
    left: 0;
    width: 100%;
    z-index: 1;
    text-align: center;
    pointer-events: none;
  }
`;

const hop = keyframes`
  0% { transform: scale(1.2, 0.76) translateY(6px); }
  40% { transform: scale(0.92, 1.14) translateY(-14px); }
  75% { transform: scale(1.08, 0.92) translateY(2px); }
`;

const Bar = styled.nav`
  position: relative;
  display: grid;
  grid-template-columns: repeat(7, 1fr);
  margin-top: 6px;
  border: 2px solid #000000;
  background: rgb(8 9 14 / 0.66);
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.28), inset -2px -2px 0 rgb(255 255 255 / 0.12);

  & > a {
    position: relative;
    display: grid;
    place-items: center;
    height: 68px;
    -webkit-tap-highlight-color: transparent;
    touch-action: manipulation;

    &:nth-of-type(n + 2) {
      box-shadow: -2px 0 0 rgb(255 255 255 / 0.18), -4px 0 0 rgb(0 0 0 / 0.5);
    }

    &:focus-visible {
      z-index: 3;
    }
  }

  & > a > :is(svg, img) {
    pointer-events: none;
  }

  & > a:active > :is(svg, img) {
    transform: scale(0.82);
  }

  & > a[aria-current] > :is(svg, img) {
    animation: ${hop} 320ms var(--out);
  }

  ${media.mouse} {
    & > a:hover:not(:active, [aria-current]) > :is(svg, img) {
      animation: ${bob} 500ms ease-in-out infinite alternate;
    }
  }

  & small {
    position: absolute;
    top: 2px;
    left: 6px;
    color: #cfd2da;
    font-size: var(--tiny);
    line-height: 14px;
  }

  /* 没保存的改动有几项，和物品的个数写在同一个角上。 */
  & b {
    position: absolute;
    right: 5px;
    bottom: 0;
    color: var(--gold);
  }

  ${media.phone} {
    & > a {
      height: 54px;
    }
    & small {
      display: none;
    }
  }

  @media (max-height: 480px) {
    & > a {
      height: 46px;
    }
  }
`;

/* 一格宽的一层滑过去，白框是它里面的一圈，所以只动 transform。 / Slides by whole slots. */
const Frame = styled.span`
  position: absolute;
  z-index: 2;
  inset: 0 auto 0 0;
  width: calc(100% / 7);
  pointer-events: none;
  transition: transform 240ms var(--back);

  &::before {
    content: "";
    position: absolute;
    inset: -6px -4px;
    border: 4px solid #ffffff;
    box-shadow: 0 0 0 2px #000000, inset 0 0 0 2px #000000;
  }
`;

const fade = keyframes`
  0%, 70% { opacity: 1; }
  100% { opacity: 0; }
`;

const Held = styled.div`
  position: absolute;
  right: 0;
  bottom: calc(100% + 2px);
  left: 0;
  z-index: 3;
  text-align: center;
  pointer-events: none;
  opacity: 0;
  animation: ${fade} 1600ms;
`;

/** 换到哪一页，名字浮上来一会儿，和换手里的东西一样。刚打开时不浮。 */
function HeldName({ page }: { page: PageId }) {
  const first = useRef(page);
  const moved = useRef(false);
  if (page !== first.current) moved.current = true;
  return moved.current ? <Held key={page} aria-hidden>{t(PLACES[page].name)}</Held> : null;
}

function Pulse() {
  const running = useRunning();
  const sample = metrics.use((all) => all.at(-1));
  const tick = running ? sample?.tick : null;
  // 有一处卡就照那一处算：主控还是 20，站在那里的人已经走不动了。 / The slowest area decides.
  const slow = lag.use((report) => report?.now?.tps);
  const whole = tick?.window?.tps;
  const tps = whole === undefined ? undefined : Math.min(whole, slow ?? whole);
  const idle = tick?.phase === "emptyPaused" || tick?.phase === "frozen";
  // 没人时歇着、刚开起来还没量到：不是卡，心是满的。 / Resting or not measured yet is not slow.
  const hearts = !running ? 0 : idle || tps === undefined ? 20 : Math.min(20, tps);
  const lore = !running ? t("没开服", "Not running")
    : tick?.phase === "emptyPaused" ? t("没人在，世界歇着", "Nobody is on, the world rests")
    : tick?.phase === "frozen" ? t("被命令冻住了", "Frozen by a command")
    : tps === undefined ? t("还在量", "Still measuring")
    : tps >= 19 ? t("心都满着，一点不卡", "All hearts full, no lag")
    : tps >= 15 ? t("有点慢，玩起来还行", "A bit slow, still playable")
    : t("很卡，去「性能」看看为什么", "Very slow. Performance knows why");
  const known = running && !idle && tps !== undefined;
  const free = sample && sample.systemMemoryTotal ? 1 - sample.systemMemoryUsed / sample.systemMemoryTotal : 1;
  return (
    <Vitals>
      <Hearts
        value={hearts}
        low={known && tps < 13}
        label={known ? t(`TPS ${formatTenth(tps)}，满 20`, `${formatTenth(tps)} TPS of 20`) : lore}
        hint={{ title: known ? `TPS ${formatTenth(tps)}` : "TPS", lore, note: t("一颗心是 2 TPS", "One heart is 2 TPS") }}
      />
      <Food
        value={free * 10}
        max={10}
        label={t(`内存还剩 ${formatPercent(free)}`, `${formatPercent(free)} of memory free`)}
        hint={{
          title: t(`内存还剩 ${formatPercent(free)}`, `${formatPercent(free)} of memory free`),
          lore: sample && t(`Bamboo 用了 ${formatBytes(sample.processMemory)}`, `Bamboo uses ${formatBytes(sample.processMemory)}`),
          note: sample && t(`整台电脑 ${formatBytes(sample.systemMemoryTotal)}`, `${formatBytes(sample.systemMemoryTotal)} in this machine`),
        }}
      />
    </Vitals>
  );
}

function Crowd() {
  const count = players.use((view) => view.list.length);
  const running = useRunning();
  const saved = settings.use((view) => view.saved?.maxPlayers);
  const most = server.use((view) => view.snapshot?.maxPlayers) ?? saved ?? 20;
  const on = running ? count : 0;
  const title = t(`${on} 个人在玩`, `${on} playing`);
  return (
    <Level>
      <Count value={on} outline />
      <XpBar
        value={on / Math.max(1, most)}
        label={t(`${title}，最多 ${most} 个`, `${title} of ${most}`)}
        hint={{ title, hue: "#80ff20", lore: t(`最多 ${most} 个`, `Room for ${most}`) }}
      />
    </Level>
  );
}

/** 底下那一排：心、肉腿、经验条，还有切页的快捷栏。手机上它就是底部导航。 / The HUD doubles as navigation. */
export function Hud() {
  const page = usePage();
  const unsaved = settings.useUnsaved();
  return (
    <Bottom>
      <HeldName page={page} />
      <Pulse />
      <Crowd />
      <Bar aria-label={t("页面", "Pages")}>
        <Frame style={{ transform: `translateX(${PAGES.indexOf(page) * 100}%)` }} />
        {PAGES.map((each, index) => {
          const { onClick, href } = linkTo(each);
          const name = t(PLACES[each].name);
          const edits = each === "settings" && unsaved > 0;
          return (
            <a
              key={each}
              href={href}
              onClick={(event) => {
                clickSound();
                onClick(event);
              }}
              aria-current={each === page ? "page" : undefined}
              aria-label={edits ? t(`${name}，${unsaved} 项没保存`, `${name}, ${unsaved} not saved`) : name}
              {...tip({
                title: name,
                lore: t(`按 ${index + 1}`, `Press ${index + 1}`),
                note: edits ? t(`${unsaved} 项没保存`, `${unsaved} not saved`) : undefined,
              })}
            >
              <small aria-hidden>{index + 1}</small>
              <Icon name={PLACES[each].icon} dots={1.25} />
              {edits && <b aria-hidden>{unsaved}</b>}
            </a>
          );
        })}
      </Bar>
    </Bottom>
  );
}
