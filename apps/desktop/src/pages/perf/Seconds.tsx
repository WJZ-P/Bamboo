import { useEffect, useState } from "react";

import { getHistory } from "../../api";
import { formatMs, t } from "../../i18n";
import { islands, useQuiet } from "../../state/live";
import { metrics } from "../../state/performance";
import { createStore } from "../../state/store";
import { Dim, Ticks, Window } from "../../ui";

/** 三分钟，一秒一根。 */
const KEPT = 180;
/** 第几秒 → 那一秒最慢的一刻多少毫秒。 */
const seconds = createStore<ReadonlyMap<number, number>>(new Map());

function put(entries: readonly (readonly [second: number, ms: number])[]) {
  const all = new Map(seconds.get());
  let changed = false;
  for (const [second, ms] of entries) {
    if ((all.get(second) ?? -1) >= ms) continue;
    all.set(second, ms);
    changed = true;
  }
  if (!changed) return;
  const oldest = Math.max(...all.keys()) - KEPT;
  seconds.set(new Map([...all].filter(([second]) => second > oldest)));
}

/** 头一次从历史里垫上，后面跟着实时的走。 / Filled from the history, then kept up live. */
function useSeconds() {
  useEffect(() => {
    let left = false;
    void getHistory("10m", 600).then(({ fromMs, stepMs, msptPeak, islandPeak }) => {
      if (left) return;
      put(msptPeak.flatMap((ms, index) => {
        const most = Math.max(ms ?? -1, islandPeak[index] ?? -1);
        return most < 0 ? [] : [[Math.floor((fromMs + index * stepMs) / 1000), most] as const];
      }));
    }).catch(() => {}); // 历史没来也不要紧，从现在画起。 / Without it the graph starts now.
    const follow = () => {
      const sample = metrics.get().at(-1);
      const { atMs, byId } = islands.get();
      put([
        ...(sample?.tick?.window ? [[Math.floor(sample.timestampMs / 1000), sample.tick.window.peakMspt] as const] : []),
        ...(byId.size ? [[Math.floor(atMs / 1000), Math.max(...[...byId.values()].map(({ peakMs }) => peakMs))] as const] : []),
      ]);
    };
    follow();
    const stops = [metrics.subscribe(follow), islands.subscribe(follow)];
    return () => { left = true; stops.forEach((stop) => stop()); };
  }, []);
  return seconds.use((value) => value);
}

export function Seconds({ budget }: { budget: number }) {
  const all = useSeconds();
  const quiet = useQuiet();
  const [end, setEnd] = useState(() => Math.floor(Date.now() / 1000));
  const newest = all.size ? Math.max(...all.keys()) : 0;
  // 没有新数据时时间照走，右边空出来。 / Time goes on without news and leaves a gap.
  useEffect(() => {
    if (!quiet) return;
    const timer = window.setInterval(() => setEnd(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(timer);
  }, [quiet]);
  const last = quiet ? Math.max(end, newest) : newest;
  // 没有数的那一秒是 NaN，画布上什么都不画。 / NaN paints nothing, which is what a missing second is.
  const values = Array.from({ length: KEPT }, (_, index) => all.get(last - KEPT + 1 + index) ?? Number.NaN);
  const most = Math.max(0, ...values.filter((ms) => !Number.isNaN(ms)));
  const over = values.filter((ms) => ms > budget).length;
  const said = all.size
    ? t(`最近三分钟最慢的一刻 ${formatMs(most)}`, `The slowest tick in three minutes took ${formatMs(most)}`) +
      (over ? t(`，有 ${over} 秒过了线`, `, with ${over} s over the line`) : t("，没有过线", ", none over the line"))
    : t("还没有数", "No figures yet");
  return (
    <Window title={t("每刻多少毫秒", "Milliseconds per tick")}>
      <Ticks values={values} count={KEPT} limit={budget} label={said} height={140} />
      <Dim as="p" style={{ marginTop: 8 }}>{said}{t("。一根是一秒，画的是那一秒最慢的一刻", ". Each bar is one second, drawn as its slowest tick")}</Dim>
    </Window>
  );
}
