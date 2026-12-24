import { useState } from "react";
import styled from "styled-components";

import { type GameModeName, type Place, saveWorld, type WorldInfo } from "../../api";
import { errorText, formatBytes, formatNumber, formatPeople, formatSpan, n, t } from "../../i18n";
import { living } from "../../state/live";
import { players } from "../../state/players";
import { useRunning } from "../../state/server";
import { alterWorld, world } from "../../state/world";
import { Ago, Block, Button, Choices, ConfirmDialog, copyText, Dim, Empty, Facts, Field, Input, Lever, Line, NumberInput, PickList, Skeleton, Stack, Tag, toast } from "../../ui";
import { Closed } from "./Closed";
import { dimName, modeName, placeText, told } from "./words";

/** 名字、大小、出生点、边界、各个维度里有什么。 / Name, size, spawn, borders and what each dimension holds. */
export function ThisWorld() {
  const info = world.use((view) => view.info);
  const error = world.use((view) => view.error);
  const running = useRunning();
  if (!info) {
    if (!error) return <Skeleton rows={6} rowHeight={40} />;
    return <Stack><Closed /><Empty bad title={t("世界读不出来", "The world cannot be read")} note={errorText(error)} /></Stack>;
  }
  if (info.source === "none") {
    return <Stack><Closed /><Empty icon="grass" title={t(`还没有世界「${info.name}」`, `There is no world "${info.name}" yet`)} note={t("开服时会生成一个。种子和世界类型要在那之前去设置里填。", "The first start makes it. Set the seed and the world type before that, in the settings.")} /></Stack>;
  }
  return (
    <Stack $gap={18}>
      <Closed />
      <Facts
        items={[
          [t("名字", "Name"), <>{info.name}{info.hardcore && <> <Tag tone="bad">{t("极限", "Hardcore")}</Tag></>}</>],
          [t("种子", "Seed"), <Button tone="link" hint={t("点一下复制", "Click to copy")} onClick={() => void copyText(info.seed, t("种子复制好了", "Seed copied"))}>{info.seed}</Button>],
          info.size && [t("多大", "Size"), t(`${formatBytes(info.size.bytes)}，磁盘还剩 ${formatBytes(info.size.diskFree)}`, `${formatBytes(info.size.bytes)}, ${formatBytes(info.size.diskFree)} free on disk`)],
        ]}
      />
      <Saving autosave={info.autosave} at={info.lastSavedMs} running={running} />
      <DefaultMode now={info.defaultMode} running={running} />
      <Spawn spawn={info.spawn} running={running} />
      {info.borders.length > 0 && <Border borders={info.borders} running={running} />}
      {info.dims.length > 0 && (
        <Block title={t("里面有什么", "What is loaded")}>
          <Facts
            items={info.dims.map((dim) => [
              dimName(dim.id),
              t(
                `${dim.players} 个人，${formatNumber(dim.chunks)} 个区块，${formatNumber(dim.entities)} 个实体${dim.forced ? `，${formatNumber(dim.forced)} 个区块一直加载着` : ""}`,
                `${n(dim.players, "player")}, ${n(dim.chunks, "chunk")}, ${n(dim.entities, "entity", "entities")}${dim.forced ? `, ${formatNumber(dim.forced)} kept loaded` : ""}`,
              ),
            ] as const)}
          />
        </Block>
      )}
      {info.packs.length > 0 && (
        <Block title={t("数据包", "Data packs")}>
          <Line>{info.packs.map(({ id, on }) => <Tag key={id} tone={on ? "good" : "plain"}>{id}{on ? "" : t("，关着", ", off")}</Tag>)}</Line>
        </Block>
      )}
    </Stack>
  );
}

function Saving({ autosave, at, running }: { autosave: boolean; at: number | null; running: boolean }) {
  const [busy, setBusy] = useState(false);
  const [turning, setTurning] = useState(false);
  const save = async () => {
    setBusy(true);
    try {
      const { tookMs } = await saveWorld();
      toast({ title: t("存好了！", "Saved!"), text: t(`全都写进硬盘了，用了 ${formatSpan(Math.max(1000, tookMs))}`, `Everything is on disk. It took ${formatSpan(Math.max(1000, tookMs))}`), icon: "chest" });
    } catch (error) {
      toast.bad({ title: t("没存成", "The world was not saved"), text: errorText(error) });
    }
    setBusy(false);
  };
  return (
    <Block title={t("存盘", "Saving")} aside={at !== null && <Dim>{t(<>上次是 <Ago at={at} /></>, <>Last saved <Ago at={at} /></>)}</Dim>}>
      <Line $gap={18}>
        <Lever
          on={autosave}
          busy={turning}
          disabled={!running}
          note={autosave ? undefined : t("关着时一停电，没存的就没了", "While off, a power cut loses everything unsaved")}
          onChange={async (on) => {
            setTurning(true);
            await told(alterWorld({ kind: "autosave", on }), t("没改成", "It was not changed"));
            setTurning(false);
          }}
        >
          {t("自动存盘", "Save automatically")}
        </Lever>
        <Button size="small" icon="save" busy={busy} disabled={!running} onClick={() => void save()}>{t("现在存盘", "Save now")}</Button>
      </Line>
    </Block>
  );
}

const MODES: readonly GameModeName[] = ["survival", "creative", "adventure", "spectator"];
const MODE_ICONS = { survival: "pickaxe", creative: "grass", adventure: "map", spectator: "enderEye" } as const;

function DefaultMode({ now, running }: { now: GameModeName; running: boolean }) {
  const [busy, setBusy] = useState<GameModeName | null>(null);
  return (
    <Block title={t("新来的人用什么模式", "Game mode for newcomers")}>
      <Choices
        look="block"
        label={t("新来的人用什么模式", "Game mode for newcomers")}
        value={busy ?? now}
        busy={busy}
        disabled={!running}
        options={MODES.map((mode) => ({ value: mode, label: modeName(mode), icon: MODE_ICONS[mode] }))}
        onChange={async (to) => {
          setBusy(to);
          if (await told(alterWorld({ kind: "defaultMode", to }), t("没改成", "It was not changed"))) {
            toast({ title: t(`新来的人用${modeName(to)}模式`, `Newcomers get ${modeName(to).toLowerCase()} mode`), text: t("已经在的人不变", "Those already here keep theirs"), icon: MODE_ICONS[to] });
          }
          setBusy(null);
        }}
      />
    </Block>
  );
}

const Three = styled.div`
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
`;

function Spawn({ spawn, running }: { spawn: Place; running: boolean }) {
  const [asking, setAsking] = useState<"feet" | "typed" | null>(null);
  const anyone = players.use((view) => view.list.length > 0);
  return (
    <Block title={t("出生点", "Spawn")}>
      <Line>
        <span>{dimName(spawn.dim)} {placeText(spawn.x, spawn.y, spawn.z)}</span>
        <Button size="small" icon="flag" disabled={!running || !anyone} hint={running && !anyone ? t("现在没人在线", "Nobody is online") : undefined} onClick={() => setAsking("feet")}>{t("挪到某人脚下…", "Move to a player…")}</Button>
        <Button size="small" disabled={!running} onClick={() => setAsking("typed")}>{t("填坐标…", "Type it in…")}</Button>
      </Line>
      <Dim>{t("新来的人、没有床的人在这里出现。", "Where newcomers and people without a bed appear.")}</Dim>
      {asking === "feet" && <FeetDialog onClose={() => setAsking(null)} />}
      {asking === "typed" && <TypedDialog spawn={spawn} onClose={() => setAsking(null)} />}
    </Block>
  );
}

async function moveSpawn(at: Place) {
  await alterWorld({ kind: "spawn", at });
  toast({ title: t("出生点挪好了！", "The spawn has moved!"), text: `${dimName(at.dim)} ${placeText(at.x, at.y, at.z)}`, icon: "map" });
}

function FeetDialog({ onClose }: { onClose: () => void }) {
  const list = players.use((view) => view.list);
  const byN = living.use((view) => view.byN);
  const [who, setWho] = useState<string | null>(null);
  const man = list.find(({ uuid }) => uuid === who);
  const at = man && byN.get(man.n);
  return (
    <ConfirmDialog
      title={t("把出生点挪到谁脚下？", "Move the spawn to whom?")}
      confirm={t("就放这里", "Put it there")}
      blocked={!at || at.y === null}
      onConfirm={() => {
        if (at && at.y !== null) return moveSpawn({ dim: at.dim, x: Math.floor(at.x), y: Math.floor(at.y), z: Math.floor(at.z) });
      }}
      onClose={onClose}
    >
      <PickList
        label={t("谁脚下", "Whose feet")}
        value={who}
        onChange={setWho}
        options={list.map(({ n: number, uuid, name }) => {
          const now = byN.get(number);
          return { value: uuid, label: name, head: uuid, disabled: !now || now.y === null, note: now && `${dimName(now.dim)} ${placeText(now.x, now.y, now.z)}` };
        })}
      />
    </ConfirmDialog>
  );
}

const whole = (text: string) => (/^\s*-?\d{1,8}\s*$/.test(text) ? Number(text) : null);

function TypedDialog({ spawn, onClose }: { spawn: Place; onClose: () => void }) {
  const dims = world.use((view) => view.info?.dims) ?? [];
  const [dim, setDim] = useState(spawn.dim);
  const [text, setText] = useState([spawn.x, spawn.y, spawn.z].map((part) => String(Math.floor(part))));
  const [x, y, z] = text.map(whole);
  const bad = x === null || y === null || z === null;
  return (
    <ConfirmDialog
      title={t("出生点放在哪？", "Where should the spawn be?")}
      note={t("在游戏里按 F3 能看到自己的坐标。", "Press F3 in the game to see your coordinates.")}
      confirm={t("就放这里", "Put it there")}
      blocked={bad}
      onConfirm={() => {
        if (!bad) return moveSpawn({ dim, x, y, z });
      }}
      onClose={onClose}
    >
      {dims.length > 1 && <Choices label={t("哪个维度", "Dimension")} value={dim} options={dims.map(({ id }) => ({ value: id, label: dimName(id) }))} onChange={setDim} />}
      <Three>
        {(["X", t("Y（高度）", "Y (height)"), "Z"] as const).map((name, index) => (
          <Field key={name} label={name}>
            <Input inputMode="text" value={text[index]} invalid={whole(text[index]) === null} onChange={(value) => setText(text.map((old, at) => (at === index ? value : old)))} />
          </Field>
        ))}
      </Three>
    </ConfirmDialog>
  );
}

const WIDEST = 59_999_968;

function Border({ borders, running }: { borders: WorldInfo["borders"]; running: boolean }) {
  const [asking, setAsking] = useState<string | null>(null);
  const chosen = borders.find(({ dim }) => dim === asking);
  return (
    <Block title={t("世界边界", "World border")}>
      <Facts
        items={borders.map((border) => [
          dimName(border.dim),
          <Line key={border.dim}>
            <span>
              {border.size >= WIDEST ? t("没有收小过", "As wide as it goes") : t(`边长 ${formatNumber(border.size)} 格，中心 ${Math.floor(border.x)}, ${Math.floor(border.z)}`, `${formatNumber(border.size)} blocks wide around ${Math.floor(border.x)}, ${Math.floor(border.z)}`)}
              {border.leftMs > 0 && t(`，正在变成 ${formatNumber(border.targetSize)}，还要 ${formatSpan(border.leftMs)}`, `, on its way to ${formatNumber(border.targetSize)} for another ${formatSpan(border.leftMs)}`)}
            </span>
            <Button size="small" disabled={!running} aria-label={t(`改${dimName(border.dim)}的边界`, `Change the border of the ${dimName(border.dim)}`)} onClick={() => setAsking(border.dim)}>{t("改…", "Change…")}</Button>
          </Line>,
        ] as const)}
      />
      {chosen && <BorderDialog border={chosen} onClose={() => setAsking(null)} />}
    </Block>
  );
}

function BorderDialog({ border, onClose }: { border: WorldInfo["borders"][number]; onClose: () => void }) {
  const [size, setSize] = useState(Math.min(WIDEST, Math.max(1, Math.round(border.targetSize))));
  const [x, setX] = useState(Math.round(border.x));
  const [z, setZ] = useState(Math.round(border.z));
  const [seconds, setSeconds] = useState(0);
  const byN = living.use((view) => view.byN);
  const list = players.use((view) => view.byN);
  const outside = [...byN.values()].filter((each) => each.dim === border.dim && Math.max(Math.abs(each.x - x), Math.abs(each.z - z)) > size / 2)
    .flatMap((each) => list.get(each.n)?.name ?? []);
  return (
    <ConfirmDialog
      title={t(`${dimName(border.dim)}的边界`, `Border of the ${dimName(border.dim)}`)}
      note={t("走到边上会被一道墙挡住，人在外面会一直掉血。", "A wall stops people at the edge, and anyone outside keeps losing health.")}
      confirm={t("改成这样", "Set it")}
      width={540}
      onConfirm={async () => {
        await alterWorld({ kind: "border", dim: border.dim, size, center: [x, z], seconds });
        toast({ title: t("边界改好了！", "The border is set!"), text: seconds ? t(`${formatSpan(seconds * 1000)}里慢慢挪过去`, `It moves there over ${formatSpan(seconds * 1000)}`) : t("地图上的蓝色虚线就是它", "It is the dashed blue line on the map"), icon: "barrier" });
      }}
      onClose={onClose}
    >
      <Field label={t("边长", "Width")}><NumberInput value={size} min={1} max={WIDEST} step={100} unit={t("格", "blocks")} onChange={setSize} /></Field>
      <Line $gap={14}>
        <Field label={t("中心 X", "Centre X")}><NumberInput value={x} min={-29_999_984} max={29_999_984} step={16} onChange={setX} /></Field>
        <Field label={t("中心 Z", "Centre Z")}><NumberInput value={z} min={-29_999_984} max={29_999_984} step={16} onChange={setZ} /></Field>
      </Line>
      <Field label={t("用多久慢慢挪过去", "Take this long to move")}><NumberInput value={seconds} min={0} max={86_400} step={10} unit={t("秒", "seconds")} onChange={setSeconds} /></Field>
      {outside.length > 0 && <p style={{ color: "var(--bad)" }}>{t(`${formatPeople(outside)} 现在在这个范围外面，会受伤。`, `${formatPeople(outside)} would be outside and get hurt.`)}</p>}
      <div><Button size="small" icon="undo" onClick={() => { setSize(WIDEST); setX(0); setZ(0); }}>{t("放到最大", "As wide as it goes")}</Button></div>
    </ConfirmDialog>
  );
}
