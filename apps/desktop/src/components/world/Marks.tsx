import { type RefObject, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { type PlayerInfo, runCommand } from "../../api";
import { avatarOf } from "../../art/avatar";
import { Glyph, Item } from "../../art/Pix";
import { actOn } from "../../lib/actOn";
import { copyValue } from "../../lib/copy";
import { dimensionName, formatPeople, placeText } from "../../lib/format";
import type { PlayerAction } from "../../lib/playerActions";
import { told } from "../../lib/told";
import type { IslandNow, Living } from "../../state/frames";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { useServer } from "../../state/ServerContext";
import { toastStore } from "../../state/toastStore";
import { useRosters } from "../../state/useRosters";
import { world } from "../../state/world";
import { appear, screenSurface } from "../../theme/mixins";
import { PlayerActionDialog } from "../players/PlayerActionDialog";
import { PlayerDialog } from "../players/PlayerDialog";
import { Button, ConfirmDialog, Select } from "../ui";
import type { Hand } from "./hand";
import type { Sight, Spot } from "./MapPanel";
import { gather } from "./view";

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
  /* 手指要点得到：看着是头像那么大，能点的多出一圈，44 高。 / A larger area for fingers than the face shows. */
  margin: -10px 0 0 -8px;
  padding: 10px 8px;
  border: 0;
  background: none;

  & > img {
    display: block;
    width: 24px;
    height: 24px;
    outline: 2px solid #ffffff;
    box-shadow: 0 0 0 4px #000000;
    @media (prefers-reduced-motion: no-preference) {
      transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring};
    }
  }
  & > b { margin-left: 2px; padding: 0 4px; background: #000000; color: #ffffff; font-weight: normal; line-height: 20px; }

  &[data-slow] > img { outline-color: #ff5a4a; }
  &[data-old] { opacity: 0.6; }
  &[data-on] > img { outline-color: #80ff20; }

  &:hover { z-index: 2; }
  @media (hover: hover) and (prefers-reduced-motion: no-preference) {
    &:hover > img { transform: translateY(-3px) scale(1.15); }
  }
  &:active > img { transform: scale(0.94); }
  &:focus-visible { z-index: 2; outline: 2px solid ${({ theme }) => theme.color.gold}; outline-offset: -4px; }
`;

const Home = styled.span`
  position: absolute;
  display: block;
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
  ${screenSurface}
  position: absolute;
  z-index: 3;
  top: 0;
  left: 0;
  width: max-content;
  max-width: min(340px, 100% - 16px);
  padding: 10px 12px 12px;
  background-color: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  line-height: 1.45;
  cursor: default;
  user-select: text;
  -webkit-user-select: text;
  touch-action: auto;

  & > div { display: grid; gap: 8px; ${appear} }
  header { display: flex; gap: 10px; align-items: center; }
  header > img { width: 32px; height: 32px; }
  header > div { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  footer { display: flex; flex-wrap: wrap; gap: 6px; }
  footer img { width: 16px; height: 16px; }
  small { display: block; color: ${({ theme }) => theme.color.textDim}; font-size: 14px; }
`;

interface Man extends Living {
  info: PlayerInfo;
}

/** 三秒以上没有新消息的岛，上面的人画淡。 */
const OLD_MS = 3000;

function trouble(island: IslandNow | undefined, old: number | undefined) {
  if (island?.state === "stuck" || (old ?? 0) > OLD_MS) return "这一片没有反应了，标的是卡住前在哪。";
  if (island?.state === "slow") return `这一片有点卡，一秒只跑 ${Math.round(island.tps)} 刻。`;
  return null;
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
  const [person, setPerson] = useState<PlayerInfo | null>(null);
  const [action, setAction] = useState<PlayerAction | null>(null);
  const rosters = useRosters(person !== null);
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

  const opened = spot?.kind === "people" ? people.filter(({ n }) => spot.who.includes(n)) : [];
  const at = spot?.kind === "land" ? spot : opened[0];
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

  // 点开的人走了、下线了，卡片跟着收。 / The card closes when everyone in it has left.
  const gone = spot?.kind === "people" && !opened.length;
  useLayoutEffect(() => {
    if (gone) onSpot(null);
  }, [gone, onSpot]);
  useLayoutEffect(() => {
    // 键盘打开的，焦点跟进去。 / Keyboard users follow the card.
    if (spot?.key) card.current?.querySelector<HTMLElement>("button")?.focus();
  }, [spot]);

  const order = [...groups].sort((a, b) => a.x - b.x || a.z - b.z);
  const current = Math.min(walk, order.length - 1);
  const close = () => onSpot(null);
  return (
    <>
      <Layer ref={layer} role="group" aria-label="在这里的人">
        {spawn?.dim === dim && (
          <Home style={{ left: left(spawn.x) - 16, top: top(spawn.z) - 28 }} title={`世界出生点 ${placeText(spawn.x, spawn.y, spawn.z)}`}>
            <Item name="sign" />
          </Home>
        )}
        {order.map((group, index) => {
          const names = group.items.map(({ info }) => info.name);
          const first = group.items[0];
          const slow = group.items.some(({ island }) => (byId.get(island)?.state ?? "ok") !== "ok");
          const old = quiet || group.items.every(({ island }) => (stale.get(island) ?? 0) > OLD_MS);
          const wide = Math.min(3, names.length) * 28 - 4;
          const open = spot?.kind === "people" && spot.who.includes(first.n);
          return (
            <Pin
              key={first.n}
              type="button"
              tabIndex={index === current ? 0 : -1}
              data-slow={slow || undefined}
              data-old={old || undefined}
              data-on={open || undefined}
              aria-label={names.length > 8 ? `${names.slice(0, 8).join("、")}等 ${names.length} 人` : names.join("、")}
              title={formatPeople(names)}
              style={{ transform: `translate(${left(group.x) - Math.round(wide / 2)}px, ${top(group.z) - 12}px)` }}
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
                hand.touched.current = true;
                onSpot(open ? null : { kind: "people", who: group.items.map(({ n }) => n), key: event.detail === 0 });
              }}
            >
              {group.items.slice(0, 3).map(({ info }) => <img key={info.uuid} src={avatarOf(info.uuid)} alt="" draggable={false} />)}
              {names.length > 3 && <b>+{names.length - 3}</b>}
            </Pin>
          );
        })}
        {spot?.kind === "land" && <Cross style={{ left: left(spot.x), top: top(spot.z) }} />}
      </Layer>
      {spot && at && (
        <Card ref={card} data-card="" role="group" aria-label="点开的这一处">
          {spot.kind === "land"
            ? <LandCard key={`${spot.x},${spot.z}`} dim={dim} x={Math.floor(spot.x)} z={Math.floor(spot.z)} onClose={close} />
            : <PeopleCard people={opened} sight={sight} hand={hand} onOpen={setPerson} onClose={close} />}
        </Card>
      )}
      {person && <PlayerDialog key={person.uuid} who={person} control={rosters} onAct={setAction} onClose={() => setPerson(null)} />}
      {action && <PlayerActionDialog action={action} onClose={() => setAction(null)} />}
    </>
  );
}

const Close = ({ onClose }: { onClose: () => void }) => (
  <Button type="button" $size="small" $square aria-label="收起" title="收起" onClick={onClose}><Glyph name="cross" /></Button>
);

function LandCard({ dim, x, z, onClose }: { dim: string; x: number; z: number; onClose: () => void }) {
  const running = useServer().phase === "running";
  const anyone = players.use((view) => view.list.length > 0);
  const [asking, setAsking] = useState(false);
  return (
    <div>
      <header>
        <div>{x}, {z}<small>{dimensionName(dim)}</small></div>
        <Close onClose={onClose} />
      </header>
      <footer>
        <Button type="button" $size="small" onClick={() => void copyValue("坐标", `${x} ${z}`, { icon: "map" })}>复制坐标</Button>
        {running && <Button type="button" $size="small" disabled={!anyone} title={anyone ? undefined : "现在没人在线"} onClick={() => setAsking(true)}>传人过来…</Button>}
      </footer>
      {asking && <SendDialog to={{ dim, x, z }} onClose={() => setAsking(false)} onDone={onClose} />}
    </div>
  );
}

function PeopleCard({ people, sight, hand, onOpen, onClose }: {
  people: readonly Man[];
  sight: Sight;
  hand: Hand;
  onOpen: (who: PlayerInfo) => void;
  onClose: () => void;
}) {
  const [asking, setAsking] = useState(false);
  const stale = living.use((view) => view.stale);
  const byId = islands.use((view) => view.byId);
  const count = players.use((view) => view.list.length);
  if (!people.length) return null;
  const [man] = people;
  const bad = trouble(byId.get(man.island), stale.get(man.island));
  if (people.length > 1) {
    return (
      <div>
        <header><div>{formatPeople(people.map(({ info }) => info.name))}{bad && <small>{bad}</small>}</div><Close onClose={onClose} /></header>
        <footer>
          {people.slice(0, 6).map(({ info }) => (
            <Button key={info.uuid} type="button" $size="small" aria-haspopup="dialog" onClick={() => onOpen(info)}><img src={avatarOf(info.uuid)} alt="" />{info.name}</Button>
          ))}
          <Button type="button" $size="small" $variant="bamboo" onClick={() => {
            const view = sight.get();
            onClose();
            hand.fly({ x: man.x, z: man.z, scale: Math.min(8, view.scale * 4) });
          }}>放大看</Button>
        </footer>
      </div>
    );
  }
  const where = placeText(man.x, man.y, man.z);
  return (
    <div>
      <header>
        <img src={avatarOf(man.info.uuid)} alt="" />
        <div>{man.info.name}<small>{man.y === null ? `大约在 ${where}` : where}</small></div>
        <Close onClose={onClose} />
      </header>
      {bad && <small>{bad}</small>}
      <footer>
        <Button type="button" $size="small" $variant="bamboo" aria-haspopup="dialog" onClick={() => onOpen(man.info)}>看看他</Button>
        <Button type="button" $size="small" onClick={() => void copyValue("坐标", where, { icon: "map" })}>复制坐标</Button>
        <Button type="button" $size="small" disabled={count < 2} title={count < 2 ? "现在只有他一个人" : undefined} onClick={() => setAsking(true)}>传人过来…</Button>
      </footer>
      {asking && <SendDialog to={{ man: man.info }} onClose={() => setAsking(false)} onDone={onClose} />}
    </div>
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
  if (!ok) throw new Error("旁边没有站得住的地面，可能是水、岩浆或者空的。换一处再试。");
}

function SendDialog({ to, onClose, onDone }: {
  to: { man: PlayerInfo } | { dim: string; x: number; z: number };
  onClose: () => void;
  onDone: () => void;
}) {
  const everyone = players.use((view) => view.list);
  const others = everyone.filter(({ uuid }) => !("man" in to) || uuid !== to.man.uuid).sort((a, b) => a.name.localeCompare(b.name));
  const [who, setWho] = useState<string | null>(null);
  const chosen = others.find(({ uuid }) => uuid === who) ?? others[0];
  const goal = "man" in to ? to.man.name : `${to.x}, ${to.z}`;
  const go = async () => {
    if (!chosen) return;
    const done = "man" in to
      ? await actOn(chosen, { kind: "teleport", to: { player: to.man.uuid } }, { title: "传送好了", failed: "没传送成", icon: "map" })
      : await told(sendTo(chosen.uuid, to), "没传送成");
    if (!done) return;
    if (!("man" in to)) toastStore.push({ kind: "success", title: "传送好了", body: `${chosen.name} 到了 ${goal}`, avatar: chosen.uuid });
    onDone();
  };
  return (
    <ConfirmDialog title={`让谁去 ${goal}？`} onCancel={onClose}
      confirm={<Button type="button" $variant="bamboo" disabled={!chosen} onClick={() => void go()}>传送</Button>}>
      {chosen ? <Select label="让谁去" value={chosen.uuid} options={others.map(({ uuid, name }) => ({ value: uuid, label: name }))} onChange={setWho} />
        : <p>现在没有别的人在线。</p>}
      {!("man" in to) && <p>会落在旁边最近一块站得住的地面上。</p>}
    </ConfirmDialog>
  );
}
