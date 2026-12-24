import { useEffect, useMemo, useState } from "react";
import styled from "styled-components";

import { formatMs, formatNumber, formatPeople, formatSpan, n, t } from "../i18n";
import {
  Ago, Block, Book, BossBar, Button, Chart, type ChartLane, Choices, type Column, Count, Empty, Facts, Fold, Food, Head, Hearts, Icon,
  IconButton, Line, Notice, Ping, Rows, type RowsProps, Sign, Skeleton, Slot, type SlotProps, Slots, type Sort, Stack, TabPanel, Tabs, Tag, Ticks, toast,
  When, Window, XpBar,
} from "../ui";
import { DAY_FROM, DAY_STEP, HISTORY, NOW, PEOPLE, type Person } from "./data";
import { Group, Sample } from "./Sample";

const goods = (): SlotProps[] => [
  { icon: "bamboo", name: t("基础命令", "Essentials"), lore: t("家、传送点、私信、昵称", "Homes, warps, messages, nicknames") },
  { icon: "shield", name: t("领地", "Lands"), hue: "#ffff55", lore: t("圈一块地，别人拆不了", "Claim land nobody else can touch"), count: 14 },
  { icon: "sign", name: t("箱子菜单", "Chest menus"), hue: "#55ffff", lore: t("点一下买东西、传送", "Shop and warp with a click"), count: 3 },
  { icon: "gem", name: t("拍卖行", "Auctions"), hue: "#ff55ff", lore: t("玩家之间买卖", "Players trade with each other"), count: 64 },
  { icon: "bolt", name: t("天气锁", "Weather lock"), lore: t("一直是晴天", "Always sunny") },
  { icon: "scroll", name: t("进服欢迎", "Welcome"), lore: t("进来先看一段话", "Greets people who join") },
  { icon: "memory", name: t("区块预热", "Pregenerator"), hue: "#ffff55", lore: t("提前生成周围的地形", "Generates terrain ahead of time") },
];

export function Goods() {
  const [tab, setTab] = useState<"on" | "more" | "all">("on");
  const [chosen, setChosen] = useState(1);
  const list = goods();
  return (
    <Group id="goods" title={t("物品格：放上去看说明，紫边提示跟着鼠标", "Slots, with the purple tooltip")}>
      <Tabs
        id="goods-tabs" label={t("看哪些", "Which")} value={tab} onChange={setTab}
        tabs={[
          { id: "on", label: t("装了的", "Installed"), icon: "plugin", count: list.length },
          { id: "more", label: t("还能装", "Available"), icon: "scroll" }, { id: "all", label: t("全部", "All"), icon: "gem" },
        ]}
      />
      <TabPanel id="goods-tabs" tab={tab}>
        <Window label={t("插件", "Plugins")}>
          <Slots label={t("插件", "Plugins")}>
            {list.map((item, index) => (
              <Slot
                key={item.name} {...item} note={t("每刻 0.02 毫秒", "0.02 ms a tick")} selected={index === chosen} onClick={() => setChosen(index)}
                busy={index === 4} invalid={index === 2} disabled={index === 5}
              />
            ))}
            <Slot /> <Slot /> <Slot />
          </Slots>
        </Window>
      </TabPanel>
    </Group>
  );
}

const Folk = styled.div`
  height: 254px;
`;

const folk: Column<Person>[] = [
  { id: "name", title: "", cell: (person) => <>{person.name}<Hearts value={person.hp} /></> },
  { id: "ping", title: "", width: "28px", align: "end", phone: "end", cell: (person) => <Ping ms={person.ping} /> },
];
const some = PEOPLE.slice(0, 6);
const byId = (person: Person) => person.id;
const face = (person: Person) => <Head id={person.id} />;
const manage: RowsProps<Person>["action"] = (person) => ({
  label: t("管理", "Manage"), name: t(`管理 ${person.name}`, `Manage ${person.name}`),
  run: () => toast({ title: person.name, text: person.place(), icon: "head" }),
});

export function Folks() {
  const [chosen, setChosen] = useState<string | null>(PEOPLE[1].id);
  return (
    <Group id="folks" title={t("玩家：血量就是他现在的血量", "Players, with the health they have right now")}>
      <Folk>
        <Rows
          label={t("在玩的人", "Players on")} items={some} id={byId} columns={folk} lead={face} action={manage} selected={chosen}
          onOpen={(person) => setChosen(person.id)}
        />
      </Folk>
      <Sample name={t("头像", "Heads")}>
        {([24, 32, 40, 56] as const).map((size, index) => <Head key={size} id={PEOPLE[index].id} size={size} name={PEOPLE[index].name} />)}
        <Head id={PEOPLE[4].id} away name={PEOPLE[4].name} />
      </Sample>
    </Group>
  );
}

export function Bars() {
  const [tps, setTps] = useState(20);
  const [people, setPeople] = useState(9);
  const [backup, setBackup] = useState(-1);
  useEffect(() => {
    if (backup < 0) return;
    const timer = setTimeout(() => {
      setBackup(backup >= 100 ? -1 : backup + 4);
      if (backup >= 100) toast({ title: t("备份好了！", "Backed up!"), text: t("1.2 GB，用了 8 秒", "1.2 GB in 8 s"), icon: "chest" });
    }, 130);
    return () => clearTimeout(timer);
  }, [backup]);
  return (
    <Group id="bars" title={t("血、饥饿、经验、Boss 条", "Hearts, hunger, experience, boss bar")}>
      <Sample name={t("一颗心 2 TPS，少了就抖", "Two TPS a heart. They tremble when low")}>
        <Hearts value={tps} low={tps <= 12} label={`TPS ${tps}`} hint={{ title: `TPS ${tps}`, lore: t("十颗心都满着，一点不卡", "All ten full: no lag at all") }} />
        <Food value={7} max={10} label={t("内存还剩 70%", "70% of memory left")} hint={t("内存还剩 7 成", "70% of memory left")} />
        <Button size="small" onClick={() => setTps(tps === 20 ? 11 : 20)}>
          {t("假装卡一下", "Pretend to lag")}
        </Button>
      </Sample>
      <Sample name={t("经验条和会跳的数", "Experience and its number")}>
        <Count value={people} outline />
        <XpBar value={people / 20} label={t(`${people} 个人在玩，最多 20`, `${people} of 20 players`)} />
        <IconButton size="small" icon="plus" label={t("来一个人", "One more")} onClick={() => setPeople(people + 1)} />
      </Sample>
      <Sample name={t("快满了、超了", "Nearly full, over")}>
        <XpBar value={0.8} tone="gold" label={t("40 毫秒，上限 50", "40 ms of 50")} />
        <XpBar value={1.1} tone="bad" label={t("56 毫秒，上限 50", "56 ms of 50")} />
      </Sample>
      <Sample name={t("后台的事", "Background jobs")}>
        <BossBar
          className="wide" title={t("正在备份", "Backing up")} value={Math.max(0, backup) / 100}
          onCancel={backup < 0 ? undefined : () => setBackup(-1)}
        />
        <Button size="small" disabled={backup >= 0} onClick={() => setBackup(0)}>
          {t("跑一次备份", "Run a backup")}
        </Button>
        <BossBar className="wide" title={t("正在算要多久", "Working out how long")} value={null} />
        <BossBar className="wide" title={t("恢复没做成", "Could not restore")} value={0.62} invalid note={t("磁盘满了，还差 800 MB", "The disk is full, 800 MB short")} />
      </Sample>
      <Sample name={t("延迟", "Ping")}>
        {[41, 220, 402, 1500].map((ms) => <Ping key={ms} ms={ms} />)}
      </Sample>
    </Group>
  );
}

export function Signs() {
  const [copied, setCopied] = useState(false);
  return (
    <Group id="signs" title={t("告示牌和书", "Signs and books")}>
      <Sign
        title="竹林小镇" // verbatim
        lines={[t("一切正常，9 个人在玩", "All good, 9 players on"), "192.168.1.20:25565", copied ? t("已复制，发给朋友吧", "Copied. Send it to a friend") : t("点一下复制地址", "Click to copy the address")]}
        label={t("复制地址", "Copy the address")}
        onClick={() => setCopied(!copied)}
      />
      <Sign tone="bad" title={t("昨天 03:12 停了", "Stopped yesterday 03:12")} lines={[t("世界存好了，端口被占着", "The world is saved. The port was taken")]} />
      <Book
        title={t("领地", "Lands")}
        pages={[
          t("圈一块地，别人拆不了。\n\n手里拿木锄头，左键点一个角，右键点对角，再打 /land claim。", "Claim land nobody else can touch.\n\nHold a wooden hoe, left-click one corner, right-click the opposite one, then type /land claim."),
          t("一个人最多圈三块，每块最大 64×64。", "Three claims a person, up to 64×64 each."),
        ]}
      />
    </Group>
  );
}

export function Words() {
  const [open, setOpen] = useState(true);
  return (
    <Group id="words" title={t("标签、提示条、空的", "Tags, notices and nothing yet")}>
      <Sample name={t("标签", "Tags")}>
        <Tag>{t("管理员", "Operator")}</Tag>
        <Tag tone="good">{t("开着", "On")}</Tag>
        <Tag tone="wait">{t("重启后生效", "After a restart")}</Tag>
        <Tag tone="bad">{t("慢", "Slow")}</Tag>
      </Sample>
      <Sample name={t("提示条", "Notices")}>
        <Stack className="wide" $gap={8}>
          <Notice tone="bad">{t("和服务器断开了，正在重连", "Connection lost, retrying")}</Notice>
          <Notice tone="wait" icon="clock" action={<Button size="small">{t("重启", "Restart")}</Button>}>
            {t("2 项改动要重启才生效", "2 changes need a restart")}
          </Notice>
        </Stack>
      </Sample>
      <Sample name={t("展开的一行", "Fold")}>
        <div className="wide">
          <Fold icon="warning" tone="bad" title={t("西南 960 格慢了，在生成新区块", "Slow to the southwest, generating chunks")} end={formatSpan(120_000)} open={open} onToggle={() => setOpen(!open)}>
            <Facts items={[[t("几点", "When"), <When key="a" at={NOW - 1_860_000} />], [t("谁在那", "Who"), formatPeople(["RedstoneLi"])], [t("离现在", "Ago"), <Ago key="b" at={Date.now() - 180_000} />]]} />
          </Fold>
          <Fold icon="chest" title={t("今天 20:00，自动", "Today 20:00, automatic")} end="1.2 GB" open={false} onToggle={() => {}}>
            {null}
          </Fold>
        </div>
      </Sample>
      <Sample name={t("空的、没读到、还没到", "Empty, failed, loading")}>
        <Empty className="wide" icon="head" title={t("还没人来", "Nobody here yet")} note={t("把地址发给朋友，进来的人会站在这里", "Send a friend the address and they will show up here")}>
          <Button size="small">{t("复制地址", "Copy address")}</Button>
        </Empty>
        <Empty className="wide" bad title={t("名单读不出来", "Could not read the list")} note={t("banned-players.json 第 3 行坏了", "Line 3 of banned-players.json is broken")} />
        <Skeleton className="wide" rows={2} />
      </Sample>
    </Group>
  );
}

const lanes = (): ChartLane[] => [
  {
    id: "ms", name: t("每刻耗时", "Tick time"), values: HISTORY.map((point) => point?.ms ?? null), peaks: HISTORY.map((point) => point?.peak ?? null),
    format: formatMs, limit: { value: 50, label: t("50 毫秒，过了就卡", "50 ms. Over that it lags") },
  },
  { id: "players", name: t("人数", "Players"), values: HISTORY.map((point) => point?.players ?? null), format: (value) => t(`${formatNumber(value)} 人`, n(value, "player")) },
  { id: "memory", name: t("内存", "Memory"), values: HISTORY.map((point) => point?.memory ?? null), format: (value) => `${value.toFixed(2)} GB` },
];

export function Charts() {
  const [range, setRange] = useState<"live" | "day">("live");
  const [lag, setLag] = useState(false);
  const [ticks, setTicks] = useState(() => Array.from({ length: 200 }, (_, index) => 6 + ((index * 37) % 11) / 2 + (index % 61 === 7 ? 18 : 0)));
  const [span, setSpan] = useState<string | null>("a");
  const day = useMemo(lanes, []);
  useEffect(() => {
    if (range !== "live") return;
    const timer = setInterval(() => setTicks((old) => [...old.slice(1), lag ? 52 + Math.random() * 20 : 6 + Math.random() * 6]), 50);
    return () => clearInterval(timer);
  }, [range, lag]);
  return (
    <Group id="charts" title={t("每刻多少毫秒", "Milliseconds a tick")} wide>
      <Line style={{ marginBottom: 12 }}>
        <Choices
          label={t("看多久", "Range")} value={range} onChange={setRange}
          options={[{ value: "live", label: t("最近 10 秒", "Last 10 s") }, { value: "day", label: t("24 小时", "24 hours") }]}
        />
        {range === "live" && (
          <Button size="small" onClick={() => setLag(!lag)}>
            {t("假装卡一下", "Pretend to lag")}
          </Button>
        )}
      </Line>
      {range === "live" ? (
        <Ticks values={ticks} label={t("最近十秒每刻用了多少毫秒", "Milliseconds each tick took over the last ten seconds")} />
      ) : (
        <Chart
          label={t("过去 24 小时", "Last 24 hours")} from={DAY_FROM} step={DAY_STEP} lanes={day} gap={t("没开服", "Not running")} selected={span} onSelect={setSpan}
          spans={[
            {
              id: "a", fromMs: DAY_FROM + 427 * DAY_STEP, toMs: DAY_FROM + 436 * DAY_STEP, label: t("卡了 27 分钟，在生成新区块", "Slow for 27 min, generating chunks"),
              flag: t("卡了 27 分钟", "Slow for 27 min"), reason: t("在生成新区块", "Generating chunks"),
            },
          ]}
        />
      )}
    </Group>
  );
}

const table = (): Column<Person>[] => [
  { id: "name", title: t("名字", "Name"), width: "2fr", sortable: true, cell: (person) => <>{person.name}<Hearts value={person.hp} /></> },
  { id: "place", title: t("在哪", "Where"), width: "2fr", phone: "none", cell: (person) => <>{person.place()} {person.slow && <Tag tone="bad">{t("慢", "Slow")}</Tag>}</> },
  { id: "minutes", title: t("玩了", "Played"), sortable: true, align: "end", phone: "none", cell: (person) => formatSpan(person.minutes * 60_000) },
  { id: "ping", title: t("延迟", "Ping"), width: "72px", sortable: true, align: "end", phone: "end", cell: (person) => <Ping ms={person.ping} /> },
];

const High = styled.div`
  height: 480px;
`;

/** 名单多长，滚动测试用 `?rows=200`。 */
const LONG = Number(new URLSearchParams(location.search).get("rows")) || 500;

export function Tables() {
  const [sort, setSort] = useState<Sort>({ by: "name", down: false });
  const [chosen, setChosen] = useState<string | null>(null);
  const columns = useMemo(table, []);
  const items = useMemo(() => {
    const by = sort.by as "name" | "minutes" | "ping";
    return PEOPLE.slice(0, LONG).sort((a, b) => (a[by] > b[by] ? 1 : -1) * (sort.down ? -1 : 1));
  }, [sort]);
  return (
    <Group id="tables" title={t(`名单，${formatNumber(LONG)} 人`, `A list of ${formatNumber(LONG)}`)} wide>
      <High>
        <Rows
          label={t("所有人", "Everyone")} items={items} id={byId} columns={columns} lead={face} sort={sort} onSort={setSort} selected={chosen}
          onOpen={(person) => setChosen(person.id)}
        />
      </High>
      <Block title={t("没有人的时候", "When there is nobody")}>
        <Rows label={t("封禁的人", "Banned")} items={[]} id={byId} columns={columns} empty={<Empty icon="barrier" title={t("一个都没封", "Nobody is banned")} />} />
      </Block>
      <Line>
        <Icon name="map" /> <Icon name="grass" /> <Icon name="crown" /> <Icon name="pickaxe" /> <Icon name="torch" /> <Icon name="bucket" /> <Icon name="apple" /> <Icon name="night" />
      </Line>
    </Group>
  );
}
