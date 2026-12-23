import { useState } from "react";

import {
  Block, Button, Chart, Checkbox, Empty, Facts, Field, IconButton, Input, Link, Meter, NumberInput, Pips, Pixel, Rows,
  Segmented, Select, Skeleton, Split, Switch, Tabs, Tag, Toasts, toast, Asks, ask, MenuButton, PopoverButton, Face, Notice,
} from "../ui";

const people = Array.from({ length: 400 }, (_, i) => ({ id: `${i}00000-${i * 7}`, name: `Player_${i}`, ping: (i * 37) % 420 }));
const from = Date.now() - 24 * 3600e3;
const ms = Array.from({ length: 480 }, (_, i) => (i > 200 && i < 230 ? null : 8 + Math.sin(i / 20) * 4 + (i > 380 && i < 390 ? 60 : 0)));

/** 部件样张。 */
export function Gallery() {
  const [mode, setMode] = useState("survival");
  const [on, setOn] = useState(true);
  const [count, setCount] = useState(7);
  const [tab, setTab] = useState("online");
  const [who, setWho] = useState<string | null>(null);
  const [text, setText] = useState("");
  return (
    <>
      <Split side={<Block title="右栏"><Facts items={[["在哪", "出生点附近"], ["血量", <Pips key="h" label="血量" value={13} max={20} />]]} /></Block>}>
        <div style={{ overflow: "auto", padding: 20, display: "grid", gap: 16 }}>
          <Pixel>一切正常，9 个人在玩</Pixel>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
            <Button>普通</Button><Button kind="go">主要</Button><Button kind="bare">平的</Button><Button kind="danger">危险</Button>
            <Button kind="link">链接样</Button><Button busy>忙</Button><Button busy={0.4}>备份中 40%</Button><Button disabled>停用</Button>
            <IconButton icon="cross" label="关闭" /><Link href="#/players">去玩家页</Link>
            <Button onClick={() => void ask({ title: "停止服务器？", note: "9 个人会掉线。", confirm: "停止", danger: true })}>弹窗</Button>
            <Button onClick={() => toast("坐标复制好了", { label: "撤销", run: () => {} })}>通知</Button>
            <Button onClick={() => toast.bad("没存上：磁盘满了")}>出错</Button>
            <PopoverButton panel={() => <Input placeholder="说点什么" />}>展开</PopoverButton>
            <MenuButton items={[{ label: "重启…", onClick: () => {} }, { label: "停止…", onClick: () => {} }]}>操作</MenuButton>
          </div>
          <Notice tone="bad" action={<Button>现在重试</Button>}><b>和面板的连接断了</b>，正在重连。</Notice>
          <Field label="名字" note="朋友在列表里看到的" error={text ? undefined : "名字不能是空的"}><Input value={text} onChange={setText} /></Field>
          <Field inline label="备份留几份"><NumberInput value={count} onChange={setCount} min={1} max={32} unit="份" /></Field>
          <Field inline label="白名单"><Switch checked={on} onChange={setOn} /></Field>
          <Select label="模式" value={mode} onChange={setMode} options={[{ value: "survival", label: "生存" }, { value: "creative", label: "创造", note: "随便飞" }]} />
          <Segmented label="模式" value={mode} onChange={setMode} options={[{ value: "survival", label: "生存" }, { value: "creative", label: "创造" }]} />
          <Checkbox checked={on} onChange={setOn}>连他的网络一起封</Checkbox>
          <Meter value={11.6} max={100} limit={50} label="最忙的岛" /><Tag tone="bad">慢，每秒 11.3 刻</Tag>
          <Chart label="过去 24 小时" from={from} step={180e3} gap="没开服" selected="a"
            spans={[{ id: "a", fromMs: from + 380 * 180e3, toMs: from + 390 * 180e3, label: "卡过", flag: "卡了 2 分钟", reason: "在生成新区块" }]}
            lanes={[{ id: "ms", name: "每刻耗时", values: ms, format: (v) => `${v.toFixed(1)} 毫秒`, limit: { value: 50, label: "上限 50 毫秒，超过就卡" } },
              { id: "n", name: "人数", values: ms.map((v) => (v === null ? null : Math.round(v / 3))), format: (v) => `${v} 人` }]} />
          <Empty title="还没人来"><Button>复制邀请</Button></Empty>
          <Skeleton rows={3} />
          <Tabs label="看哪些人" value={tab} onChange={setTab} tabs={[{ id: "online", label: "在线", count: 9 }, { id: "past", label: "来过的", count: 4 }]} />
          <div style={{ height: 300, display: "flex" }}>
            <Rows label="在线的人" items={people} id={(p) => p.id} selected={who} onOpen={(p) => setWho(p.id)} lead={(p) => <Face id={p.id} />}
              columns={[{ id: "name", title: "名字", cell: (p) => p.name, sortable: true }, { id: "ping", title: "延迟", align: "end", width: "96px", cell: (p) => `${p.ping} 毫秒`, phone: "end" }]}
              onSort={() => {}} />
          </div>
        </div>
      </Split>
      <Asks />
      <Toasts />
    </>
  );
}
