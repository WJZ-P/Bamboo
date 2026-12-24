import { useMemo, useState } from "react";
import styled, { keyframes } from "styled-components";

import { askRestart, cancelRestart, restartLater } from "../../app/power";
import { hrefTo, linkTo, useRoute } from "../../app/route";
import { L, t } from "../../i18n";
import { fieldOf, FIELDS, GROUPS, type SettingField } from "../../settings/fields";
import { settingsSearch } from "../../settings/settingsSearch";
import { players } from "../../state/players";
import { server, usePhase } from "../../state/server";
import { settings } from "../../state/settings";
import { Block, Button, Dim, Empty, Icon, Link, Line, media, Notice, pressed, SearchInput, Skeleton, Stack, Tag, tiled, Window } from "../../ui";
import { PanelRoom } from "./Panel";
import { Repair } from "./Repair";
import { Room } from "./Room";
import { SettingRow } from "./Row";
import { namesOf } from "./save";
import { SaveBar } from "./SaveBar";

const Page = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: 16px;
  max-width: 880px;
  min-height: 100%;
  margin: 0 auto;

  & > h1 {
    text-align: center;
  }
`;

const enter = keyframes`
  from { transform: scale(0.94); opacity: 0; }
`;
const Inside = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 16px;
  animation: ${enter} 200ms var(--out);
`;

const Doors = styled.nav`
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 14px 18px;

  ${media.phone} {
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
  }
`;

/* 游戏选项里那种大石头按钮。 / The big stone buttons of the options screen. */
const Door = styled.a`
  display: flex;
  align-items: center;
  gap: 14px;
  min-height: 64px;
  padding: 6px 18px 10px;
  border: 2px solid #000000;
  background-color: #6f6f6f;
  ${tiled("stone")}
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.45), inset -2px -6px 0 rgb(0 0 0 / 0.45), 0 4px 0 rgb(0 0 0 / 0.4);
  transition: transform 120ms var(--out), filter 120ms;

  & > span {
    flex: 1;
    min-width: 0;
  }

  & small {
    display: block;
    color: #e4e4ea;
    font-size: 14px;
    line-height: 18px;
  }

  ${media.mouse} {
    &:hover {
      border-color: #ffffff;
      transform: translateY(-2px);
      filter: brightness(1.12);
    }
  }

  &:active {
    transform: translateY(4px);
    box-shadow: inset 2px 4px 0 rgb(0 0 0 / 0.45), inset -2px -2px 0 rgb(255 255 255 / 0.2);
  }
`;

const PANEL = { id: "panel", title: L("这个界面", "This interface"), icon: "gear", note: L("语言、点击声、动效、登录着的设备", "Language, sounds, motion, signed-in devices") } as const;

/** 常有人在设置里找、其实在别处的。 / Looked for here but living elsewhere. */
const ELSEWHERE = [
  { to: hrefTo("world", "rules"), name: L("游戏规则", "Game rules"), words: "游戏规则 死亡不掉落 掉落 互相伤害 命令方块 怪物 随机刻 睡觉 gamerule rules keep inventory pvp combat command block monsters" }, // verbatim
  { to: hrefTo("world"), name: L("世界：时间、天气、边界、出生点", "World: time, weather, border, spawn"), words: "时间 白天 晚上 天气 下雨 世界边界 出生点 下界 末地 地图 time weather rain border spawn nether end map" }, // verbatim
  { to: hrefTo("world", "backups"), name: L("备份和恢复", "Backups"), words: "备份 恢复 回档 存档 backup restore rollback save" }, // verbatim
  { to: hrefTo("players", "bans"), name: L("封禁名单", "Banned players"), words: "封禁 黑名单 解封 外挂 踢 ban cheat kick" }, // verbatim
  { to: hrefTo("players", "operators"), name: L("管理员", "Operators"), words: "管理员 权限 op operator admin permission" }, // verbatim
  { to: hrefTo("plugins"), name: L("插件", "Plugins"), words: "插件 模组 plugin mod addon" }, // verbatim
  { to: hrefTo("console"), name: L("控制台：公告、命令、日志", "Console: announcements, commands, logs"), words: "公告 广播 命令 日志 重载 say broadcast command log" }, // verbatim
  { to: hrefTo("perf"), name: L("性能：内存、处理器、卡顿", "Performance: memory, CPU, lag"), words: "内存 处理器 卡 延迟 性能 memory ram cpu lag tps" }, // verbatim
  { to: hrefTo("settings", "panel"), name: L("这个界面", "This interface"), words: "语言 声音 动效 设备 令牌 密码 登录 language sound motion device token password" }, // verbatim
];

function Found({ query }: { query: string }) {
  const fields = useMemo(() => settingsSearch(FIELDS, query), [query]);
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const places = ELSEWHERE.filter(({ words: known }) => words.every((word) => known.includes(word)));
  return (
    <Window label={t("找到的设置", "Settings found")}>
      <Stack>
        {places.length > 0 && (
          <Line>
            <Dim>{t("也许在这里：", "Perhaps over here:")}</Dim>
            {places.map(({ to, name }) => <Link key={to} tone="stone" size="small" href={to}>{t(name)}</Link>)}
          </Line>
        )}
        {fields.length > 0 ? <div>{fields.map((field) => <SettingRow key={field.key} field={field} />)}</div> : (
          <Empty
            icon="search"
            title={places.length ? t("设置里没有，去上面那里看看。", "Not among the settings. Try the place above.") : t("没有找到。", "Nothing found.")}
            note={places.length ? undefined : t("换个说法试试，比如「难度」「端口」「view」。", 'Try another word, such as "difficulty" or "port".')}
          />
        )}
      </Stack>
    </Window>
  );
}

/** 一进来：搜索和八类。 */
function Hall() {
  const [query, setQuery] = useState("");
  const draft = settings.use((view) => view.draft);
  const waiting = server.use((view) => view.snapshot?.waiting);
  const inside = (id: string, keys: readonly string[]) => keys.filter((key) => fieldOf(key)?.group === id).length;
  return (
    <Inside>
      <SearchInput label={t("找设置：难度、端口、人数…", "Find a setting: difficulty, port, players…")} value={query} onChange={setQuery} />
      {query.trim() ? <Found query={query} /> : (
        <Doors aria-label={t("设置的分类", "Setting groups")}>
          {[...GROUPS, PANEL].map(({ id, title, note, icon }) => {
            const { href, onClick } = linkTo("settings", id);
            const edited = inside(id, Object.keys(draft));
            const waits = inside(id, waiting ?? []);
            return (
              <Door key={id} href={href} onClick={(event) => { pressed(event, "stone", { count: 10 }); onClick(event); }}>
                <Icon name={icon} />
                <span>
                  {t(title)}{t("…", "…")}
                  <small>{t(note)}</small>
                </span>
                {edited > 0 ? <Tag tone="wait">{t(`${edited} 项没存`, `${edited} unsaved`)}</Tag>
                  : waits > 0 && <Tag>{t(`${waits} 项等重启`, `${waits} waiting`)}</Tag>}
              </Door>
            );
          })}
        </Doors>
      )}
    </Inside>
  );
}

/** 改过、还没存的，都摆在一起看。撤回了的留在原地，免得手底下的东西跳走。 */
function Changes() {
  const draft = settings.use((view) => view.draft);
  const [seen, setSeen] = useState<readonly string[]>(() => Object.keys(draft));
  const fresh = Object.keys(draft).filter((key) => !seen.includes(key));
  if (fresh.length) setSeen([...seen, ...fresh]);
  const fields = FIELDS.filter((field) => seen.includes(field.key));
  if (!Object.keys(draft).length) {
    return <Window><Empty icon="check" title={t("没有没保存的改动。", "Nothing is unsaved.")}><Link tone="stone" href={hrefTo("settings")}>{t("回到设置", "Back to the settings")}</Link></Empty></Window>;
  }
  const groups = GROUPS.map((group): [typeof group, SettingField[]] => [group, fields.filter((field) => field.group === group.id)]);
  return (
    <Window label={t("没保存的改动", "Unsaved changes")}>
      {groups.filter(([, list]) => list.length).map(([group, list]) => (
        <Block key={group.id} title={t(group.title)}>
          <div>{list.map((field) => <SettingRow key={field.key} field={field} />)}</div>
        </Block>
      ))}
    </Window>
  );
}

/** 存好了、要重启才用得上的。 */
function Waiting() {
  const waiting = server.use((view) => view.snapshot?.waiting);
  const planned = server.use((view) => view.snapshot?.restartPlanned);
  const phase = usePhase();
  const count = players.use((view) => view.list.length);
  if (phase !== "running" || !waiting?.length) return null;
  return (
    <Notice
      tone="wait"
      icon="clock"
      action={
        <>
          {planned
            ? <Button size="small" onClick={() => void cancelRestart()}>{t("不等着重启了", "Cancel the restart")}</Button>
            : count > 0 && <Button size="small" onClick={() => void restartLater()}>{t("没人了再重启", "Restart once empty")}</Button>}
          <Button size="small" onClick={() => void askRestart()}>{t("现在重启…", "Restart now…")}</Button>
        </>
      }
    >
      {t(`${namesOf(waiting)}已经存好，重启以后才用上。`, `Saved, but only in use after a restart: ${namesOf(waiting)}.`)}
      {planned && t("最后一个人走了就重启。", " It restarts when the last player leaves.")}
    </Notice>
  );
}

function Clashes() {
  const clashes = settings.use((view) => view.clashes);
  const { rest } = useRoute();
  if (!clashes.length || rest[0] === "changes") return null;
  return (
    <Notice tone="wait" icon="warning" action={<Link tone="stone" size="small" href={hrefTo("settings", "changes")}>{t("挑一下用谁的", "Choose which to keep")}</Link>}>
      {t(`你改的时候，别处也改了：${namesOf(clashes)}。还没存。`, `Also changed elsewhere while you were editing: ${namesOf(clashes)}. Nothing is saved yet.`)}
    </Notice>
  );
}

/**
 * 设置。地址：`#/settings/<哪一类>/<哪一项>`，类在 `settings/fields.ts` 的 `GROUPS`；`changes` 是没保存的那些，
 * `panel` 是这个界面自己的。改动都攒在 `state/settings`，走开、刷新都还在。
 *
 * Settings, one group per address. Edits gather in `state/settings` and survive leaving and reloading.
 */
export default function SettingsPage() {
  const { rest: [room, key] } = useRoute();
  const ready = settings.use((view) => view.saved !== null);
  const broken = settings.use((view) => view.error !== null);
  const stopped = usePhase() === "stopped";
  // 类分错了（旧收藏）但认得那一项，就去它真的在的地方。 / Old links still find their setting.
  const group = GROUPS.find(({ id }) => id === (key ? fieldOf(key)?.group : undefined)) ?? GROUPS.find(({ id }) => id === room);
  const title = room === "changes" ? t("没保存的改动", "Unsaved changes") : room === "panel" ? t(PANEL.title) : group ? t(group.title) : t("设置", "Settings");
  const at = room === "changes" || room === "panel" ? room : group?.id;
  return (
    <Page>
      <h1>{title}</h1>
      {at && <div><Link tone="stone" size="small" icon="back" href={hrefTo("settings")}>{t("所有设置", "All settings")}</Link></div>}
      {room === "panel" ? <Inside key="panel"><PanelRoom /></Inside>
        : broken ? <Repair />
        : !ready ? <Window><Skeleton rows={6} /></Window> : (
          <>
            <Clashes />
            <Waiting />
            {room === "changes" ? <Inside key="changes"><Changes /></Inside>
              : group ? <Inside key={group.id}><Room group={group.id} target={key} /></Inside>
              : <Hall />}
            {stopped && group && <Dim>{t("服务器没开着，存好以后下次开服就用上。", "The server is stopped. What you save is in use from the next start.")}</Dim>}
          </>
        )}
      {!broken && <SaveBar />}
    </Page>
  );
}
