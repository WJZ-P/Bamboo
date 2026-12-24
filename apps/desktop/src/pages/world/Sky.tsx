import { useEffect, useRef, useState } from "react";
import styled from "styled-components";

import type { DifficultyName, Weather } from "../../api";
import { errorText, formatNumber, formatSpan, t } from "../../i18n";
import { players } from "../../state/players";
import { useRunning } from "../../state/server";
import { alterWorld, rules, useWorldClock, world } from "../../state/world";
import { Block, Button, Choices, copyText, Dim, Empty, Grow, Icon, Lever, Line, media, Skeleton, Stack, toast } from "../../ui";
import { Closed } from "./Closed";
import { difficultyName, told, weatherName, worldTime } from "./words";

/* 一天横着铺开：左边天亮，右边又快天亮。底下是草地。 */
const Heaven = styled.label`
  position: relative;
  display: block;
  height: 60px;
  overflow: clip;
  border: 2px solid #000000;
  background:
    linear-gradient(transparent 70%, #3f8f27 70% 76%, #5c3d22 76%),
    linear-gradient(90deg, #ffb36b 0, #8fc3ff 6%, #6aa8ff 25%, #8fc3ff 44%, #ff9a5a 51%, #3a2c5c 55%, #0d1230 62% 90%, #4a3560 96%, #ffb36b 100%);
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.35), inset -2px -2px 0 rgb(0 0 0 / 0.4);

  & > input {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    opacity: 0;
    cursor: grab;
    touch-action: pan-y;
  }

  & > input:active {
    cursor: grabbing;
  }

  /* 走道比整条窄一个太阳，挪的时候只动 transform。 */
  & > div {
    position: absolute;
    top: 2px;
    right: 40px;
    left: 0;
    height: 40px;
    pointer-events: none;
    transition: transform 240ms var(--out);
  }

  &[data-held] > div {
    transition: none;
  }

  &:focus-within {
    outline: 2px solid var(--focus);
    outline-offset: 4px;
  }

  ${media.mouse} {
    &:hover:not([data-off]) > div {
      filter: brightness(1.2);
    }
  }

  &:active:not([data-off]) svg {
    transform: scale(0.88);
  }

  &[data-off] {
    filter: saturate(0.4) brightness(0.75);
    & > input {
      cursor: not-allowed;
    }
  }
`;

const isNight = (time: number) => time > 12_500 && time < 23_500;
const TICK_MS = 50;

export function Sky() {
  const info = world.use((view) => view.info);
  const error = world.use((view) => view.error);
  const clock = useWorldClock();
  const running = useRunning();
  if (!info || !clock) {
    if (!error) return <Skeleton rows={4} />;
    return <Stack><Closed /><Empty bad title={t("世界读不出来", "The world cannot be read")} note={errorText(error)} /></Stack>;
  }
  if (info.source === "none") {
    return (
      <Stack>
        <Closed />
        <Empty icon="grass" title={t("还没有世界", "There is no world yet")} note={t("开服时会生成一个，那以后就能在这里换时间、天气和难度。", "Starting the server makes one. Then time, weather and difficulty can be changed here.")} />
      </Stack>
    );
  }
  return (
    <Stack $gap={18}>
      <Closed />
      <Time day={clock.day} time={clock.dayTime} running={running} />
      <WeatherPick now={info.weather} left={info.weatherLeftTicks} running={running} />
      <DifficultyPick now={info.difficulty} hardcore={info.hardcore} locked={info.difficultyLocked} running={running} />
    </Stack>
  );
}

function Time({ day, time, running }: { day: number; time: number; running: boolean }) {
  const seed = world.use((view) => view.info?.seed ?? "");
  const moving = world.use((view) => view.info?.timeRunning ?? false);
  const empty = players.use((view) => view.list.length === 0);
  const { value: list } = rules.useAnswer();
  const flows = list?.find(({ id }) => id === "minecraft:advance_time")?.value;
  /** 正拖着的，或者刚松手、还没回音的。 */
  const [held, setHeld] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const pressing = useRef(false);
  const waiting = useRef(0);
  useEffect(() => () => window.clearTimeout(waiting.current), []);
  const shown = held ?? time;

  const send = async (to: number) => {
    window.clearTimeout(waiting.current);
    setHeld(to);
    setBusy(true);
    if (await told(alterWorld({ kind: "time", to }), t("时间没改成", "The time was not changed"))) {
      toast({ title: t(`现在是 ${worldTime(to)}`, `It is ${worldTime(to)} now`), text: isNight(to) ? t("天黑了，怪物要出来了", "It is dark, and monsters are about") : t("天亮着", "It is light out"), icon: isNight(to) ? "night" : "day" });
    }
    setBusy(false);
    setHeld(null);
  };
  const stands = !running || moving ? null
    : flows === false ? t("时间停着：规则「时间会走」关着", "Time stands still: the rule \"Time passes\" is off")
    : empty ? t("没人在玩，世界歇着，时间也停着", "Nobody is playing, so the world rests and time with it")
    : flows === undefined ? null
    : t("时间停着：有人用 /tick freeze 冻住了", "Time stands still: someone froze it with /tick freeze");
  return (
    <Stack>
      <Line>
        <Grow style={{ flexBasis: 220 }}><h2>{t(`第 ${formatNumber(day + 1)} 天，${worldTime(shown)}`, `Day ${formatNumber(day + 1)}, ${worldTime(shown)}`)}</h2></Grow>
        <Button tone="bare" size="small" icon="copy" hint={t("复制种子", "Copy the seed")} onClick={() => void copyText(seed, t("种子复制好了", "Seed copied"))}>
          {t("种子", "Seed")} {seed}
        </Button>
      </Line>
      <Heaven data-off={running ? undefined : ""} data-held={held !== null && !busy ? "" : undefined}>
        <div style={{ transform: `translateX(${(shown / 24_000) * 100}%)` }}>
          <Icon name={isNight(shown) ? "night" : "day"} dots={1.25} />
        </div>
        <input
          type="range"
          aria-label={t("几点了，左右拖", "Time of day")}
          aria-valuetext={worldTime(shown)}
          min={0}
          max={23_999}
          step={held === null ? 1 : 250}
          value={shown}
          disabled={!running || busy}
          onPointerDown={() => { pressing.current = true; }}
          onPointerUp={() => {
            pressing.current = false;
            if (held !== null && !busy) void send(held);
          }}
          onPointerCancel={() => { pressing.current = false; setHeld(null); }}
          onKeyDown={(event) => {
            const way = { ArrowLeft: -1000, ArrowDown: -1000, ArrowRight: 1000, ArrowUp: 1000 }[event.key];
            if (!way || busy) return;
            event.preventDefault();
            const to = Math.min(23_999, Math.max(0, shown + way));
            setHeld(to);
            // 连着按几下只改一次。 / Several presses make one change.
            window.clearTimeout(waiting.current);
            waiting.current = window.setTimeout(() => void send(to), 600);
          }}
          onChange={(event) => {
            const to = Math.min(23_999, Math.round(Number(event.target.value) / 250) * 250);
            setHeld(to);
            if (!pressing.current) {
              window.clearTimeout(waiting.current);
              waiting.current = window.setTimeout(() => void send(to), 600);
            }
          }}
        />
      </Heaven>
      <Line>
        {([[1000, t("早上", "Morning")], [6000, t("中午", "Noon")], [13_000, t("天黑", "Dusk")], [18_000, t("半夜", "Midnight")]] as const).map(([to, name]) => (
          <Button key={to} size="small" disabled={!running} busy={busy && held === to} onClick={() => void send(to)}>{name}</Button>
        ))}
        {stands && <Dim>{stands}</Dim>}
      </Line>
      {running && flows === false && (
        <Lever on={false} onChange={() => void told(alterWorld({ kind: "rule", id: "minecraft:advance_time", value: true }), t("没改成", "It was not changed"))}>
          {t("让时间重新走起来", "Let time pass again")}
        </Lever>
      )}
    </Stack>
  );
}

const left = (ticks: number) => formatSpan(ticks * TICK_MS);

function WeatherPick({ now, left: ticks, running }: { now: Weather; left: number | null; running: boolean }) {
  const [busy, setBusy] = useState<Weather | null>(null);
  const pick = async (to: Weather) => {
    setBusy(to);
    if (await told(alterWorld({ kind: "weather", to }), t("天气没改成", "The weather was not changed"))) {
      toast({ title: { clear: t("放晴了", "The sky cleared"), rain: t("下雨了", "It started to rain"), thunder: t("打雷了", "A thunderstorm began") }[to], icon: { clear: "day", rain: "rain", thunder: "storm" }[to] as "day" });
    }
    setBusy(null);
  };
  return (
    <Block
      title={t("天气", "Weather")}
      aside={running && (
        <Dim>
          {ticks === null ? t("不会自己变", "It will not change by itself")
            : now === "clear" ? t(`还会晴 ${left(ticks)}`, `Clear for another ${left(ticks)}`)
            : t(`还有 ${left(ticks)} 变天`, `Changes in ${left(ticks)}`)}
        </Dim>
      )}
    >
      <Choices
        look="block"
        label={t("天气", "Weather")}
        value={busy ?? now}
        busy={busy}
        disabled={!running}
        onChange={(to) => void pick(to)}
        options={[
          { value: "clear", label: weatherName("clear"), icon: "day", note: t("太阳出来，僵尸白天会着火", "The sun is out and burns zombies") },
          { value: "rain", label: weatherName("rain"), icon: "rain", note: t("火会灭，钓鱼快一些；冷的地方是下雪", "Fires go out and fish bite sooner. Cold places get snow") },
          { value: "thunder", label: weatherName("thunder"), icon: "storm", note: t("会落雷，白天也刷怪物", "Lightning strikes and monsters spawn even by day") },
        ]}
      />
    </Block>
  );
}

function DifficultyPick({ now, hardcore, locked, running }: { now: DifficultyName; hardcore: boolean; locked: boolean; running: boolean }) {
  const [busy, setBusy] = useState<DifficultyName | null>(null);
  const pick = async (to: DifficultyName) => {
    setBusy(to);
    if (await told(alterWorld({ kind: "difficulty", to }), t("难度没改成", "The difficulty was not changed"))) {
      toast({ title: t(`难度换成${difficultyName(to)}了`, `The difficulty is ${difficultyName(to).toLowerCase()} now`), text: to === "peaceful" ? t("怪物都不见了", "The monsters are gone") : t("马上生效，下次开服也是它", "In effect at once and after restarts"), icon: "sword" });
    }
    setBusy(null);
  };
  return (
    <Block
      title={t("难度", "Difficulty")}
      aside={hardcore ? <Dim>{t("极限模式固定是困难", "Hardcore is always hard")}</Dim> : locked && <Dim>{t("游戏里锁住了，这里照样能改", "Locked in the game, but it can be changed here")}</Dim>}
    >
      <Choices
        look="block"
        label={t("难度", "Difficulty")}
        value={busy ?? now}
        busy={busy}
        disabled={!running || hardcore}
        onChange={(to) => void pick(to)}
        options={[
          { value: "peaceful", label: difficultyName("peaceful"), icon: "sapling", note: t("不刷怪物，血会自己回，不会饿", "No monsters, health comes back and nobody starves") },
          { value: "easy", label: difficultyName("easy"), icon: "bread", note: t("怪物打人轻一些", "Monsters hit less hard") },
          { value: "normal", label: difficultyName("normal"), icon: "shield", note: t("原版的样子", "The usual game") },
          { value: "hard", label: difficultyName("hard"), icon: "sword", note: t("僵尸会砸门，饿了会饿死", "Zombies break doors and hunger can kill") },
        ]}
      />
    </Block>
  );
}
