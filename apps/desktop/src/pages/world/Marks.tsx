import { type RefObject, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { playerAction, type PlayerInfo, runCommand } from "../../api";
import { hrefTo } from "../../app/route";
import { formatPeople, t } from "../../i18n";
import type { IslandNow, Living } from "../../state/frames";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { useRunning } from "../../state/server";
import { world } from "../../state/world";
import { Button, ConfirmDialog, copyText, Dim, Head, Icon, IconButton, Link, media, onDark, PickList, pressed, tip, toast, windowFace } from "../../ui";
import type { Hand } from "./hand";
import type { Sight, Spot } from "./MapView";
import { gather } from "./view";
import { dimName, placeText } from "./words";

const Layer = styled.div`
  position: absolute;
  top: 50%;
  left: 50%;
  width: 0;
  height: 0;
`;

const Pin = styled.button`
  position: absolute;
  top: 0;
  left: 0;
  display: flex;
  gap: 4px;
  align-items: center;
  padding: 0;
  filter: drop-shadow(2px 3px 0 rgb(0 0 0 / 0.5));
  /* 手指要点得到：看着是头像那么大，能点的多出一圈。 / A larger area for fingers than the face shows. */
  &::before {
    content: "";
    position: absolute;
    inset: -8px;
  }

  & > img {
    outline: 2px solid #ffffff;
    box-shadow: 0 0 0 4px #000000;
    transition: transform 120ms var(--back);
  }

  & > b {
    margin-left: 2px;
    padding: 0 4px;
    background: #000000;
    color: #ffffff;
    text-shadow: none;
    font-size: var(--tiny);
    line-height: 18px;
  }

  &[data-slow] > img {
    outline-color: #ff5a4a;
  }

  &[data-old] {
    opacity: 0.55;
  }

  &[data-on] > img {
    outline-color: #80ff20;
  }

  ${media.mouse} {
    &:hover {
      z-index: 2;
      & > img {
        transform: translateY(-4px) scale(1.2);
      }
    }
  }

  &:active > img {
    transform: scale(0.92);
  }

  &:focus-visible {
    z-index: 2;
    outline: 2px solid #1d4fb8;
    outline-offset: 6px;
  }
`;

const Home = styled.span`
  position: absolute;
  display: block;
  filter: drop-shadow(2px 2px 0 rgb(0 0 0 / 0.6));
`;

const Cross = styled.i`
  position: absolute;
  width: 14px;
  height: 14px;
  border: 2px solid #ffffff;
  box-shadow: 0 0 0 2px #000000, inset 0 0 0 2px #000000;
  transform: translate(-50%, -50%);
  pointer-events: none;
`;

const Card = styled.div`
  position: absolute;
  z-index: 3;
  top: 0;
  left: 0;
  display: grid;
  gap: 8px;
  width: max-content;
  max-width: min(360px, 100% - 16px);
  padding: 8px 12px 12px;
  cursor: default;
  user-select: text;
  -webkit-user-select: text;
  touch-action: auto;
  ${windowFace}
  ${onDark}

  & > header {
    display: flex;
    gap: 10px;
    align-items: center;
  }

  & > header > div {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & > div {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  ${media.phone} {
    width: calc(100% - 16px);
    max-width: none;
  }
`;

interface Man extends Living {
  info: PlayerInfo;
}

/** 三秒以上没有新消息的岛，上面的人画淡。 */
const OLD_MS = 3000;

function howIs(island: IslandNow | undefined, old: number | undefined) {
  if (island?.state === "stuck" || (old ?? 0) > OLD_MS) return t("这一片卡住了，标的是卡住前在哪", "This area is stuck; shown where they last were");
  if (island?.state === "slow") return t(`这一片慢了，每秒 ${Math.round(island.tps)} 刻`, `This area is slow, ${Math.round(island.tps)} ticks a second`);
  return island ? t(`满速，每秒 ${Math.round(island.tps)} 刻`, `Full speed, ${Math.round(island.tps)} ticks a second`) : null;
}

/** 地图上面的东西：出生点、人、点开的那一处。 / What stands on the map: the spawn, people, the opened spot. */
export function Marks({ dim, sight, land, hand, spot, onSpot }: {
  dim: string;
  sight: Sight;
  land: RefObject<HTMLElement | null>;
  hand: Hand;
  spot: Spot | null;
  onSpot: (spot: Spot | null) => void;
}) {
  const scale = sight.use((view) => view.scale);
  const byN = living.use((view) => view.byN);
  const stale = living.use((view) => view.stale);
  const byId = islands.use((view) => view.byId);
  const list = players.use((view) => view.byN);
  const spawn = world.use((view) => view.info?.spawn);
  const quiet = useQuiet();
  const [walk, setWalk] = useState(0);
  const layer = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);

  const people = useMemo(
    () => [...byN.values()].flatMap((each): Man[] => {
      const info = list.get(each.n);
      return info && each.dim === dim ? [{ ...each, info }] : [];
    }),
    [byN, list, dim],
  );
  const groups = useMemo(() => gather(people, scale), [people, scale]);

  // 坐标可能有几百万，先减去这时的画面正中，浏览器才算得准。拖动时整层一起挪，里面不用重画。
  // Offsets are from the current middle, since huge ones lose precision. Dragging moves the whole layer.
  const anchor = sight.get();
  const [ax, az] = [anchor.x, anchor.z];
  const left = (x: number) => Math.round((x - ax) * scale);
  const top = (z: number) => Math.round((z - az) * scale);

  const at = spot?.kind === "land" ? spot
    : spot ? (() => {
      const who = people.filter(({ n }) => spot.who.includes(n));
      return who.length ? { x: who[0].x, z: who[0].z } : null;
    })() : null;
  const [px, pz] = [at?.x, at?.z];

  useLayoutEffect(() => {
    const settle = () => {
      const view = sight.get();
      if (layer.current && view.scale === scale) {
        layer.current.style.transform = `translate(${Math.round((ax - view.x) * scale)}px, ${Math.round((az - view.z) * scale)}px)`;
      }
      const [sheet, box] = [card.current, land.current];
      if (!sheet || !box || px === undefined || pz === undefined) return;
      const [wide, high] = [box.clientWidth, box.clientHeight];
      const [w, h] = [sheet.offsetWidth, sheet.offsetHeight];
      const x = wide / 2 + (px - view.x) * view.scale;
      const y = high / 2 + (pz - view.z) * view.scale;
      // 人在下半边就放他上面。永远整张都在画面里。 / Above when there is no room below, and always fully in view.
      const under = y + 26 + h <= high - 8 || y < high / 2;
      const to = under ? y + 26 : y - 26 - h;
      sheet.style.transform = `translate(${Math.round(Math.max(8, Math.min(wide - w - 8, x - w / 2)))}px, ${Math.round(Math.max(8, Math.min(high - h - 8, to)))}px)`;
    };
    settle();
    return sight.subscribe(settle);
  });

  const opened = spot?.kind === "people" ? people.filter(({ n }) => spot.who.includes(n)) : [];
  // 点开的人走了、下线了，卡片跟着收。 / The card closes when everyone in it has left.
  const gone = spot?.kind === "people" && !opened.length;
  useLayoutEffect(() => {
    if (gone) onSpot(null);
  }, [gone, onSpot]);
  useLayoutEffect(() => {
    // 键盘打开的，焦点跟进去。 / Keyboard users follow the card.
    if (spot?.key) card.current?.querySelector<HTMLElement>("button, a")?.focus();
  }, [spot]);

  const order = [...groups].sort((a, b) => a.x - b.x || a.z - b.z);
  const current = Math.min(walk, order.length - 1);
  return (
    <>
      <Layer ref={layer} data-marks="" role="group" aria-label={t("在这里的人", "People here")}>
        {spawn?.dim === dim && (
          <Home style={{ left: left(spawn.x) - 8, top: top(spawn.z) - 28 }} {...tip({ title: t("世界出生点", "World spawn"), lore: placeText(spawn.x, spawn.y, spawn.z) }, { tap: true })}>
            <Icon name="flag" dots={2} />
          </Home>
        )}
        {order.map((group, index) => {
          const names = group.items.map(({ info }) => info.name);
          const first = group.items[0];
          const slow = group.items.some(({ island }) => (byId.get(island)?.state ?? "ok") !== "ok");
          const old = quiet || group.items.every(({ island }) => (stale.get(island) ?? 0) > OLD_MS);
          const wide = Math.min(3, names.length) * 28 - 4;
          const lore = howIs(byId.get(first.island), stale.get(first.island));
          return (
            <Pin
              key={first.n}
              type="button"
              tabIndex={index === current ? 0 : -1}
              data-slow={slow ? "" : undefined}
              data-old={old ? "" : undefined}
              data-on={spot?.kind === "people" && spot.who.includes(first.n) ? "" : undefined}
              aria-label={`${names.slice(0, 8).join(t("、", ", "))}${names.length > 8 ? t(`等 ${names.length} 人`, ` and ${names.length - 8} more`) : ""}`}
              style={{ transform: `translate(${left(group.x) - Math.round(wide / 2)}px, ${top(group.z) - 12}px)` }}
              {...tip({ title: formatPeople(names), lore })}
              onFocus={(event) => {
                setWalk(index);
                if (!event.currentTarget.matches(":focus-visible") || !land.current) return;
                const view = sight.get();
                const far = Math.max(
                  Math.abs(group.x - view.x) * view.scale / (land.current.clientWidth / 2 - 40),
                  Math.abs(group.z - view.z) * view.scale / (land.current.clientHeight / 2 - 40),
                );
                if (far > 1) hand.fly({ ...view, x: group.x, z: group.z });
              }}
              onKeyDown={(event) => {
                const way = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
                if (!way) return;
                event.preventDefault();
                const to = (index + way + order.length) % order.length;
                (event.currentTarget.parentElement?.querySelectorAll("button")[to] as HTMLElement).focus();
              }}
              onClick={(event) => {
                pressed(event, "xp", { count: 8, force: 0.8, pitch: 1.1 });
                hand.touched.current = true;
                const same = spot?.kind === "people" && spot.who.includes(first.n);
                onSpot(same ? null : { kind: "people", who: group.items.map(({ n }) => n), key: event.detail === 0 });
              }}
            >
              {group.items.slice(0, 3).map(({ info }) => <Head key={info.uuid} id={info.uuid} size={24} />)}
              {names.length > 3 && <b>+{names.length - 3}</b>}
            </Pin>
          );
        })}
        {spot?.kind === "land" && <Cross style={{ left: left(spot.x), top: top(spot.z) }} />}
      </Layer>
      {spot && at && (
        <Card ref={card} data-card="" role="group" aria-label={t("点开的这一处", "The chosen spot")}>
          {spot.kind === "land"
            ? <LandCard key={`${spot.x},${spot.z}`} dim={dim} x={Math.floor(spot.x)} z={Math.floor(spot.z)} onClose={() => onSpot(null)} />
            : <PeopleCard people={opened} sight={sight} hand={hand} onClose={() => onSpot(null)} />}
        </Card>
      )}
    </>
  );
}

const Close = ({ onClose }: { onClose: () => void }) => <IconButton tone="bare" size="small" icon="cross" label={t("收起", "Close")} onClick={onClose} />;

function LandCard({ dim, x, z, onClose }: { dim: string; x: number; z: number; onClose: () => void }) {
  const running = useRunning();
  const anyone = players.use((view) => view.list.length > 0);
  const [asking, setAsking] = useState(false);
  return (
    <>
      <header>
        <div>{x}, {z}<br /><Dim>{dimName(dim)}</Dim></div>
        <Close onClose={onClose} />
      </header>
      <div>
        <Button size="small" icon="copy" onClick={() => void copyText(`${x} ${z}`, t("坐标复制好了", "Coordinates copied"))}>{t("复制坐标", "Copy")}</Button>
        {running && (
          <Button size="small" icon="enderEye" disabled={!anyone} hint={anyone ? undefined : t("现在没人在线", "Nobody is online")} onClick={() => setAsking(true)}>
            {t("传人过来…", "Send someone…")}
          </Button>
        )}
      </div>
      {asking && <SendDialog to={{ dim, x, z }} onClose={() => setAsking(false)} onDone={onClose} />}
    </>
  );
}

function PeopleCard({ people, sight, hand, onClose }: { people: readonly Man[]; sight: Sight; hand: Hand; onClose: () => void }) {
  const [asking, setAsking] = useState(false);
  const stale = living.use((view) => view.stale);
  const byId = islands.use((view) => view.byId);
  const count = players.use((view) => view.list.length);
  if (!people.length) return null;
  const [man] = people;
  const state = howIs(byId.get(man.island), stale.get(man.island));
  if (people.length > 1) {
    return (
      <>
        <header>
          <div>{formatPeople(people.map(({ info }) => info.name))}<br /><Dim>{state}</Dim></div>
          <Close onClose={onClose} />
        </header>
        <div>
          {people.slice(0, 6).map(({ info }) => <Link key={info.uuid} tone="stone" size="small" href={hrefTo("players", info.uuid)}><Head id={info.uuid} size={16} />{info.name}</Link>)}
        </div>
        <div>
          <Button size="small" icon="plus" onClick={() => {
            const view = sight.get();
            onClose();
            hand.fly({ x: man.x, z: man.z, scale: Math.min(8, view.scale * 4) });
          }}>{t("放大看", "Zoom in")}</Button>
        </div>
      </>
    );
  }
  const where = placeText(man.x, man.y, man.z);
  return (
    <>
      <header>
        <Head id={man.info.uuid} size={32} />
        <div>
          {man.info.name}<br />
          <Dim>{man.y === null ? t(`大约在 ${where}`, `Around ${where}`) : where}</Dim>
        </div>
        <Close onClose={onClose} />
      </header>
      {state && <Dim>{state}</Dim>}
      <div>
        <Button size="small" icon="copy" onClick={() => void copyText(where, t("坐标复制好了", "Coordinates copied"))}>{t("复制坐标", "Copy")}</Button>
        <Button size="small" icon="enderEye" disabled={count < 2} hint={count < 2 ? t("现在只有他一个人", "Nobody else is online") : undefined} onClick={() => setAsking(true)}>
          {t("传人过来…", "Send someone…")}
        </Button>
        <Link tone="stone" size="small" icon="head" href={hrefTo("players", man.info.uuid)}>{t("看看他", "Look at them")}</Link>
      </div>
      {asking && <SendDialog to={{ man: man.info }} onClose={() => setAsking(false)} onDone={onClose} />}
    </>
  );
}

/** 落脚的地方在这么多格里找。 */
const NEAR = 8;

/**
 * 传到地上一点：地图上看不出高度，用官方的 `/spreadplayers` 让服务器自己在旁边找一块站得住的地面，不会卡进
 * 石头里、也不会从天上摔下来。下界要找屋顶以下的。
 *
 * The map knows no height, so the server's own `/spreadplayers` finds solid ground close by.
 */
async function sendTo(uuid: string, { dim, x, z }: { dim: string; x: number; z: number }) {
  const roof = dim === "minecraft:the_nether" ? "under 126 " : "";
  const { ok } = await runCommand(`execute in ${dim} run spreadplayers ${x} ${z} 0 ${NEAR} ${roof}false ${uuid}`);
  if (!ok) throw new Error(t("旁边没有站得住的地面，可能是水、岩浆或者空的。换一处再试。", "There is no solid ground there, only water, lava or air perhaps. Try another spot."));
}

function SendDialog({ to, onClose, onDone }: {
  to: { man: PlayerInfo } | { dim: string; x: number; z: number };
  onClose: () => void;
  onDone: () => void;
}) {
  const everyone = players.use((view) => view.list);
  const byN = living.use((view) => view.byN);
  const [who, setWho] = useState<string | null>(null);
  const others = everyone.filter(({ uuid }) => !("man" in to) || uuid !== to.man.uuid);
  const goal = "man" in to ? to.man.name : `${to.x}, ${to.z}`;
  return (
    <ConfirmDialog
      title={t(`让谁去 ${goal}？`, `Send who to ${goal}?`)}
      note={"man" in to ? undefined : t("会落在旁边最近一块站得住的地面上。", "They land on solid ground close by.")}
      confirm={t("传送", "Teleport")}
      blocked={!who || !others.some(({ uuid }) => uuid === who)}
      onConfirm={async () => {
        const chosen = others.find(({ uuid }) => uuid === who);
        if (!chosen) return;
        if ("man" in to) {
          const { failed } = await playerAction([chosen.uuid], { kind: "teleport", to: { player: to.man.uuid } });
          if (failed.length) {
            throw new Error({
              offline: t(`${chosen.name} 已经不在线了。`, `${chosen.name} is no longer online.`),
              protected: t("有插件不让传送他。", "A plugin does not let them be teleported."),
              noPlace: t(`${to.man.name} 已经不在线了。`, `${to.man.name} is no longer online.`),
            }[failed[0].why]);
          }
        } else await sendTo(chosen.uuid, to);
        toast({ title: t("传送好了！", "Teleported!"), text: t(`${chosen.name} 到了 ${goal}`, `${chosen.name} is at ${goal}`), icon: "enderEye" });
        onDone();
      }}
      onClose={onClose}
    >
      <PickList
        label={t("让谁去", "Who goes")}
        value={who}
        onChange={setWho}
        options={others.map(({ n, uuid, name }) => {
          const now = byN.get(n);
          return { value: uuid, label: name, head: uuid, note: now && dimName(now.dim) };
        })}
      />
    </ConfirmDialog>
  );
}
