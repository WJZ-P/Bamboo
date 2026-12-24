import { useState } from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { usePhone } from "../theme";
import {
  Button, Choices, Dim, Doll, Food, Grow, Hearts, HoldButton, Input, Line, media, Slot, type SlotProps, Slots, Stack, toast, Window, XpBar,
} from "../ui";
import { PEOPLE } from "./data";

const BLUE = "#55ffff";
const bag = (): Record<number, SlotProps> => ({
  0: { icon: "sword", name: t("小竹子的剑", "Bamboo's sword"), hue: BLUE, lore: t("锋利 IV，耐久 III", "Sharpness IV, Unbreaking III") },
  1: { icon: "pickaxe", name: t("钻石镐", "Diamond pickaxe"), hue: BLUE, lore: t("时运 III", "Fortune III") },
  2: { icon: "torch", name: t("火把", "Torch"), count: 41 }, 3: { icon: "bread", name: t("面包", "Bread"), count: 12 },
  6: { icon: "bucket", name: t("水桶", "Water bucket") }, 8: { icon: "apple", name: t("苹果", "Apple"), count: 5 },
  12: { icon: "gem", name: t("钻石", "Diamond"), count: 17 }, 17: { icon: "bamboo", name: t("竹子", "Bamboo"), count: 9 },
  20: { icon: "chest", name: t("箱子", "Chest"), count: 3 }, 24: { icon: "sapling", name: t("橡树树苗", "Oak sapling"), count: 7 },
});

const Who = styled.div`
  display: grid;
  grid-template-columns: 44px auto minmax(0, 1fr);
  gap: 8px;
  margin-bottom: 12px;

  ${media.phone} {
    grid-template-columns: 40px auto minmax(0, 1fr);
  }
`;

const Box = styled.div`
  grid-column: 1 / -1;
  max-width: 440px;
`;

/** 背包界面：几样部件放在一起是什么样，和样子页对着看。 */
export function Inventory() {
  const [mode, setMode] = useState<string>("survival");
  const phone = usePhone();
  const [say, setSay] = useState("");
  const { id, name } = PEOPLE[1];
  const things = bag();
  return (
    <Box id="inventory">
      <Window look="chest" title={name} aside={<Dim>{t("出生点附近", "Near spawn")}</Dim>}>
        <Who>
          <Slots label={t("装备", "Armour")} look="bag" columns={1}>
            <Slot icon="helmet" name={t("铁头盔", "Iron helmet")} />
            <Slot icon="chestplate" name={t("铁胸甲", "Iron chestplate")} />
            <Slot icon="leggings" name={t("铁护腿", "Iron leggings")} />
            <Slot icon="boots" name={t("铁靴子", "Iron boots")} />
          </Slots>
          <Doll id={id} name={name} scale={phone ? 5 : 6} />
          <Stack $gap={4}>
            <Hearts value={17} />
            <Food value={16} />
            <XpBar value={0.62} label={t("等级 27", "Level 27")} />
            <p>{t("等级 27，坐标 -743 68 388", "Level 27, at -743 68 388")}</p>
            <Choices
              look="icon" label={t("游戏模式", "Game mode")} value={mode} onChange={setMode}
              options={[
                { value: "creative", label: t("创造模式", "Creative"), icon: "grass" }, { value: "survival", label: t("生存模式", "Survival"), icon: "sword" },
                { value: "adventure", label: t("冒险模式", "Adventure"), icon: "map" }, { value: "spectator", label: t("旁观模式", "Spectator"), icon: "enderEye" },
              ]}
            />
          </Stack>
        </Who>
        <Stack $gap={8}>
          <Slots label={t("背包", "Inventory")} look="bag">
            {Array.from({ length: 27 }, (_, index) => <Slot key={index} {...things[index + 9]} />)}
          </Slots>
          <Slots label={t("快捷栏", "Hotbar")} look="bag">
            {Array.from({ length: 9 }, (_, index) => <Slot key={index} {...things[index]} selected={index === 0} />)}
          </Slots>
        </Stack>
        <Line $nowrap style={{ marginTop: 16 }}>
          <Input aria-label={t("私信", "Message")} placeholder={t(`私信 ${name}`, `Message ${name}`)} value={say} onChange={setSay} />
          <Button disabled={!say}>{t("发送", "Send")}</Button>
        </Line>
        <Line style={{ marginTop: 12 }}>
          <Button size="small">{t("传送到…", "Teleport…")}</Button>
          <Grow />
          <Button size="small" tone="redstone" onClick={() => toast({ title: t(`${name} 被踢出去了`, `${name} was kicked`), text: t("他还能再进来", "They can come back"), icon: "head" })}>
            {t("踢出去", "Kick")}
          </Button>
          <HoldButton size="small" onDone={() => {}}>
            {t("按住封禁", "Hold to ban")}
          </HoldButton>
        </Line>
      </Window>
    </Box>
  );
}
