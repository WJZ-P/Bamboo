import { useEffect, useRef, useState } from "react";
import styled from "styled-components";

import type { DifficultyName, Weather } from "../../api";
import { Item } from "../../art/Pix";
import { DIFFICULTY_NAMES, formatNumber, formatSpan, WEATHER_NAMES, worldTime } from "../../lib/format";
import { told } from "../../lib/told";
import { players } from "../../state/players";
import { useServer } from "../../state/ServerContext";
import { toastStore } from "../../state/toastStore";
import { alterWorld, rules, useWorldClock, world } from "../../state/world";
import { textShadow } from "../../theme/mixins";
import { Button, Segmented, Slider } from "../ui";
import { Block, Line } from "./parts";

const Clock = styled.div`
  display: flex;
  align-items: center;
  gap: 12px;
  b { font-weight: normal; font-size: ${({ theme }) => theme.font.title}; line-height: 32px; ${textShadow()} }
`;

/** 滑条的读数上面已经大字写了。 */
const TimeBar = styled.div`
  & > :last-child:not(:first-child) { display: none; }
  &[inert] { opacity: 0.5; }
`;

const isNight = (time: number) => time > 12_500 && time < 23_500;
/** 拖完、按完这么久才真的改，免得一路改过去。 */
const SETTLE_MS = 500;
const TIMES = [[1000, "早上"], [6000, "中午"], [13_000, "天黑"], [18_000, "半夜"]] as const;

export function Time() {
  const clock = useWorldClock();
  const running = useServer().phase === "running";
  const moving = world.use((view) => view.info?.timeRunning ?? false);
  const empty = players.use((view) => view.list.length === 0);
  const { value: list } = rules.useAnswer();
  const flows = list?.find(({ id }) => id === "minecraft:advance_time")?.value;
  /** 正拖着的，或者刚松手、还没回音的。 */
  const [held, setHeld] = useState<number | null>(null);
  const waiting = useRef(0);
  useEffect(() => () => window.clearTimeout(waiting.current), []);
  if (!clock) return null;
  const shown = held ?? clock.dayTime;

  const send = async (to: number) => {
    window.clearTimeout(waiting.current);
    setHeld(to);
    if (await told(alterWorld({ kind: "time", to }), "时间没改成")) {
      toastStore.push({ kind: "success", title: `现在是 ${worldTime(to)}`, body: isNight(to) ? "天黑了，怪物要出来了。" : undefined, icon: isNight(to) ? "night" : "day" });
    }
    setHeld(null);
  };
  const stands = !running || moving ? null
    : flows === false ? "时间停着：规则「时间会走」关着。"
    : empty ? "没人在玩，世界歇着，时间也停着。"
    : flows === undefined ? null
    : "时间停着：有人用 /tick freeze 冻住了。";
  return (
    <Block title="时间">
      <Clock>
        <Item name={isNight(shown) ? "night" : "day"} />
        <b>第 {formatNumber(clock.day + 1)} 天 {worldTime(shown)}</b>
      </Clock>
      <TimeBar inert={!running}>
        <Slider value={shown} min={0} max={23_750} step={250} label="几点了" text={worldTime(shown)} onChange={(to) => {
          setHeld(to);
          window.clearTimeout(waiting.current);
          waiting.current = window.setTimeout(() => void send(to), SETTLE_MS);
        }} />
      </TimeBar>
      <Line>
        {TIMES.map(([to, name]) => <Button key={to} type="button" $size="small" disabled={!running} onClick={() => void send(to)}>{name}</Button>)}
      </Line>
      {stands && <p>
        {stands}{" "}
        {flows === false && <Button type="button" $size="small"
          onClick={() => void told(alterWorld({ kind: "rule", id: "minecraft:advance_time", value: true }), "没改成")}>让时间走起来</Button>}
      </p>}
    </Block>
  );
}

const WEATHERS = (Object.keys(WEATHER_NAMES) as Weather[]).map((value) => ({ value, label: WEATHER_NAMES[value] }));
const WEATHER_NOTES = { clear: "太阳出来，僵尸白天会着火。", rain: "火会灭，钓鱼快一些；冷的地方下雪。", thunder: "会落雷，白天也刷怪物。" } as const;

export function WeatherPick() {
  const info = world.use((view) => view.info);
  const running = useServer().phase === "running";
  const [busy, setBusy] = useState<Weather | null>(null);
  if (!info) return null;
  const pick = async (to: Weather) => {
    setBusy(to);
    if (await told(alterWorld({ kind: "weather", to }), "天气没改成")) {
      toastStore.push({ kind: "success", title: { clear: "放晴了", rain: "下雨了", thunder: "打雷了" }[to], icon: ({ clear: "day", rain: "rain", thunder: "storm" } as const)[to] });
    }
    setBusy(null);
  };
  const ticks = info.weatherLeftTicks;
  const now = busy ?? info.weather;
  return (
    <Block title="天气" aside={running && (ticks === null ? "不会自己变" : info.weather === "clear" ? `还会晴 ${formatSpan(ticks * 50)}` : `${formatSpan(ticks * 50)}后变天`)}>
      <Line><Segmented value={now} options={WEATHERS} label="天气" disabled={!running || busy !== null} onChange={(to) => to !== info.weather && void pick(to)} /></Line>
      <p>{WEATHER_NOTES[now]}</p>
    </Block>
  );
}

const DIFFICULTIES = (Object.keys(DIFFICULTY_NAMES) as DifficultyName[]).map((value) => ({ value, label: DIFFICULTY_NAMES[value] }));
const DIFFICULTY_NOTES = {
  peaceful: "不刷怪物，血会自己回，不会饿。", easy: "怪物打人轻一些。", normal: "原版的样子。", hard: "僵尸会砸门，饿了会饿死。",
} as const;

export function DifficultyPick() {
  const info = world.use((view) => view.info);
  const running = useServer().phase === "running";
  const [busy, setBusy] = useState<DifficultyName | null>(null);
  if (!info) return null;
  const pick = async (to: DifficultyName) => {
    setBusy(to);
    if (await told(alterWorld({ kind: "difficulty", to }), "难度没改成")) {
      toastStore.push({ kind: "success", title: `难度换成${DIFFICULTY_NAMES[to]}了`, body: "马上生效，下次开服也是它。", icon: "sword" });
    }
    setBusy(null);
  };
  const now = busy ?? info.difficulty;
  return (
    <Block title="难度" aside={info.hardcore ? "极限模式固定是困难" : info.difficultyLocked && "游戏里锁住了，这里照样能改"}>
      <Line><Segmented value={now} options={DIFFICULTIES} label="难度" disabled={!running || info.hardcore || busy !== null}
        onChange={(to) => to !== info.difficulty && void pick(to)} /></Line>
      <p>{DIFFICULTY_NOTES[now]}</p>
    </Block>
  );
}
