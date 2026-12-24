import { useState } from "react";

import { t } from "../i18n";
import {
  Button, Choices, Field, HoldButton, IconButton, Input, Lever, Link, NumberInput, Pick, PickList, rangeText, SearchInput, Slide,
  TextArea, Tick, toast,
} from "../ui";
import { PEOPLE } from "./data";
import { Focused, Group, Sample } from "./Sample";

const later = (ms: number) => new Promise((done) => setTimeout(done, ms));

export function Buttons() {
  const [saved, setSaved] = useState(false);
  return (
    <Group id="buttons" title={t("按钮：石头平时用，竹子是主要的，红石是危险的", "Stone is ordinary, bamboo the main one, redstone dangerous")}>
      <Sample name={t("平常", "Default")}>
        <Button>{t("石头", "Stone")}</Button>
        <Button tone="bamboo" icon="check">
          {t("保存设置", "Save settings")}
        </Button>
        <Button tone="plank" icon="folder">
          {t("木板", "Planks")}
        </Button>
        <Button tone="redstone">{t("踢出去", "Kick")}</Button>
        <Button tone="bare">{t("没有底", "Bare")}</Button>
      </Sample>
      <Sample name={t("小的、大的", "Sizes")}>
        <Button size="small" icon="copy">
          {t("复制", "Copy")}
        </Button>
        <Button size="small" tone="bamboo">
          {t("加进白名单", "Allow")}
        </Button>
        <Button size="big" tone="plank">
          {t("现在备份", "Back up")}
        </Button>
      </Sample>
      <Sample name={t("停用", "Disabled")}>
        <Button disabled>{t("石头", "Stone")}</Button>
        <Button tone="bamboo" disabled>
          {t("没有改动", "No changes")}
        </Button>
        <Button tone="plank" size="small" disabled>
          {t("木板", "Planks")}
        </Button>
        <Button tone="redstone" size="small" disabled>
          {t("踢出去", "Kick")}
        </Button>
      </Sample>
      <Sample name={t("忙、出错、选中、焦点", "Busy, failed, chosen, focused")}>
        <Button busy>{t("正在存", "Saving")}</Button>
        <Button busy={0.4} tone="plank">
          {t("备份中 40%", "Backing up 40%")}
        </Button>
        <Button invalid>{t("没存上", "Not saved")}</Button>
        <Button pressed>{t("选中", "Chosen")}</Button>
        <Focused>
          <Button>{t("焦点", "Focus")}</Button>
        </Focused>
      </Sample>
      <Sample name={t("只有图标", "Icon only")}>
        <IconButton icon="cross" label={t("关闭", "Close")} />
        <IconButton icon="trash" tone="redstone" label={t("删掉", "Delete")} />
        <IconButton icon="restart" size="small" label={t("重启", "Restart")} />
        <IconButton icon="more" tone="bare" label={t("更多", "More")} />
        <IconButton icon="undo" label={t("撤销", "Undo")} disabled />
      </Sample>
      <Sample name={t("去别处", "Links")}>
        <span className="wide">
          {t("三个插件一刻一共 0.02 毫秒，卡不是它们弄的。", "Three plugins take 0.02 ms a tick, so they are not the cause. ")}
          <Link href="#buttons">{t("看插件", "See plugins")}</Link>
        </span>
        <Link href="#buttons" tone="stone" size="small">
          {t("在地图上看", "Show on map")}
        </Link>
      </Sample>
      <Sample name={t("按住才算：裂满为止", "Hold until it breaks")}>
        <HoldButton size="big" icon="stop" wide onDone={() => toast({ title: t("挖掉了！", "Broken!"), text: t("只是样子，什么都没删", "Just a sample, nothing was deleted"), icon: "warning" })}>
          {t("按住清空世界", "Hold to erase the world")}
        </HoldButton>
        <HoldButton size="small" onDone={() => later(1500).then(() => setSaved(true))}>
          {t("按住封禁", "Hold to ban")}
        </HoldButton>
        <HoldButton size="small" onDone={() => later(400).then(() => Promise.reject(new Error()))}>
          {t("按住，会失败", "Hold, will fail")}
        </HoldButton>
        <HoldButton size="small" disabled onDone={() => {}}>
          {t("按住删除", "Hold to delete")}
        </HoldButton>
        {saved && <span>{t("封了", "Banned")}</span>}
      </Sample>
    </Group>
  );
}

export function Switches() {
  const [white, setWhite] = useState(true);
  const [pvp, setPvp] = useState(false);
  const [keep, setKeep] = useState(true);
  const [some, setSome] = useState(false);
  return (
    <Group id="switches" title={t("开关：拉杆一扳，红石灯就亮", "Pull the lever and the lamp lights")}>
      <Sample name={t("拉杆", "Lever")}>
        <Lever className="wide" on={white} onChange={setWhite}>
          {t("只让白名单里的人进来", "Only let listed players in")}
        </Lever>
        <Lever className="wide" on={pvp} onChange={setPvp} note={t("拉一下马上生效", "Takes effect at once")}>
          {t("玩家可以互相伤害", "Players can hurt each other")}
        </Lever>
      </Sample>
      <Sample name={t("停用、忙、出错", "Disabled, busy, failed")}>
        <Lever on disabled onChange={() => {}}>
          {t("停用", "Disabled")}
        </Lever>
        <Lever on busy onChange={() => {}}>
          {t("忙", "Busy")}
        </Lever>
        <Lever on={false} invalid onChange={() => {}}>
          {t("出错", "Failed")}
        </Lever>
      </Sample>
      <Sample name={t("打勾", "Tick")}>
        <Tick on={keep} onChange={setKeep}>
          {t("死亡不掉落", "Keep inventory")}
        </Tick>
        <Tick on={some} mixed={!some} onChange={setSome}>
          {t("选了几个", "Some")}
        </Tick>
        <Tick on disabled onChange={() => {}}>
          {t("停用", "Disabled")}
        </Tick>
        <Tick on={false} invalid onChange={() => {}}>
          {t("出错", "Failed")}
        </Tick>
      </Sample>
      <Sample name={t("放在一项里", "In a field")}>
        <div className="wide">
          <Field inline label={t("没人的时候世界停下来", "Pause while empty")} note={t("省电，有人进来马上接着走", "Resumes as soon as someone joins")}>
            <Lever on={pvp} onChange={setPvp} />
          </Field>
        </div>
      </Sample>
    </Group>
  );
}

export function Fields() {
  const [name, setName] = useState("竹林小镇"); // verbatim
  const [find, setFind] = useState("");
  const [port, setPort] = useState("255650");
  const [keep, setKeep] = useState(7);
  const [far, setFar] = useState(10);
  const [note, setNote] = useState('[shop]\ncommand = "/shop"\nrows = 6');
  const wrong = Number(port) > 65535;
  return (
    <Group id="fields" title={t("输入：和游戏里的输入框、滑块一样", "Text boxes and sliders from the options screen")}>
      <Sample name={t("单行", "One line")}>
        <SearchInput label={t("找名字", "Find a name")} value={find} onChange={setFind} />
        <div className="wide">
          <Field label={t("名字", "Name")} note={t("朋友在服务器列表里看到的", "What friends see in their server list")}>
            <Input value={name} onChange={setName} />
          </Field>
        </div>
        <div className="wide">
          <Field label={t("端口", "Port")} error={wrong && t("最大 65535，常用 25565", "At most 65535. 25565 is usual")}>
            <Input value={port} onChange={setPort} inputMode="numeric" />
          </Field>
        </div>
        <Input aria-label={t("停用", "Disabled")} value={t("开着服改不了", "Locked while running")} disabled />
      </Sample>
      <Sample name={t("数字", "Number")}>
        <NumberInput aria-label={t("留几份", "Copies to keep")} value={keep} onChange={setKeep} min={1} max={99} unit={t("份", "copies")} />
        <span>{rangeText(1, 99)}</span>
        <NumberInput aria-label={t("停用", "Disabled")} value={3} onChange={() => {}} disabled />
      </Sample>
      <Sample name={t("滑块", "Slider")}>
        <Slide
          className="wide" label={t("视距", "View distance")} value={far} min={2} max={32} onChange={setFar}
          format={(value) => t(`${value} 区块`, `${value} chunks`)}
        />
        <Slide className="wide" label={t("停用", "Disabled")} value={8} min={2} max={32} onChange={() => {}} disabled />
      </Sample>
      <Sample name={t("多行，和书与笔", "Many lines, and a book and quill")}>
        <TextArea aria-label={t("介绍", "Description")} rows={2} placeholder={t("写点什么", "Write something")} />
        <TextArea aria-label={t("配置", "Config")} look="book" mono rows={4} value={note} onChange={setNote} />
      </Sample>
    </Group>
  );
}

export function Picks() {
  const [level, setLevel] = useState<string>("normal");
  const [world, setWorld] = useState<string>("overworld");
  const [sky, setSky] = useState<string>("clear");
  const [mode, setMode] = useState<string>("survival");
  const [who, setWho] = useState<string | null>(PEOPLE[1].id);
  return (
    <Group id="picks" title={t("选东西", "Choosing")}>
      <Sample name={t("下拉", "Drop-down")}>
        <Pick
          label={t("难度", "Difficulty")} value={level} onChange={setLevel}
          options={[
            { value: "peaceful", label: t("和平", "Peaceful"), icon: "sapling", note: t("不刷怪物，血会自己回", "No monsters; health comes back") },
            { value: "easy", label: t("简单", "Easy"), icon: "bread" },
            { value: "normal", label: t("普通", "Normal"), icon: "shield" },
            { value: "hard", label: t("困难", "Hard"), icon: "sword", note: t("僵尸会砸门", "Zombies break doors") },
            { value: "none", label: t("选不了的", "Not available"), icon: "barrier", disabled: true },
          ]}
        />
        <Pick label={t("停用", "Disabled")} value="a" onChange={() => {}} options={[{ value: "a", label: t("停用", "Disabled") }]} disabled />
        <Pick label={t("出错", "Failed")} value="a" onChange={() => {}} options={[{ value: "a", label: t("出错", "Failed") }]} invalid />
      </Sample>
      <Sample name={t("一排按钮", "A row of buttons")}>
        <Choices
          label={t("维度", "Dimension")} value={world} onChange={setWorld}
          options={[
            { value: "overworld", label: t("主世界", "Overworld") }, { value: "nether", label: t("下界", "Nether") },
            { value: "end", label: t("末地", "End"), disabled: true },
          ]}
        />
      </Sample>
      <Sample name={t("大格子", "Tiles")}>
        <Choices
          look="block" label={t("天气", "Weather")} value={sky} onChange={setSky}
          options={[
            { value: "clear", label: t("晴", "Clear"), icon: "day", note: t("还会晴 11 分钟", "Clear for 11 more minutes") },
            { value: "rain", label: t("下雨", "Rain"), icon: "rain", note: t("火会灭", "Puts out fires") },
            { value: "storm", label: t("打雷", "Thunder"), icon: "storm", note: t("小心别被劈到", "Mind the lightning") },
          ]}
        />
      </Sample>
      <Sample name={t("只有图，正在改", "Icons, one changing")}>
        <Choices
          look="icon" label={t("游戏模式", "Game mode")} value={mode} onChange={setMode} busy="adventure"
          options={[
            { value: "creative", label: t("创造模式", "Creative"), icon: "grass" }, { value: "survival", label: t("生存模式", "Survival"), icon: "sword" },
            { value: "adventure", label: t("冒险模式", "Adventure"), icon: "map" }, { value: "spectator", label: t("旁观模式", "Spectator"), icon: "enderEye" },
          ]}
        />
      </Sample>
      <Sample name={t("从人里挑一个", "Pick a person")}>
        <PickList
          className="wide" label={t("到谁身边", "To whom")} value={who} onChange={setWho}
          options={PEOPLE.slice(0, 4).map((person, index) => ({
            value: person.id, label: person.name, head: person.id, note: person.place(), disabled: index === 3,
          }))}
        />
      </Sample>
    </Group>
  );
}
