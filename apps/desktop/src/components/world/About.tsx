import { useState } from "react";
import styled from "styled-components";

import { saveWorld } from "../../api";
import { copyValue } from "../../lib/copy";
import { dimensionName, formatAgo, formatBytes, formatNumber, placeText } from "../../lib/format";
import { told } from "../../lib/told";
import { useServer } from "../../state/ServerContext";
import { toastStore } from "../../state/toastStore";
import { world } from "../../state/world";
import { Button } from "../ui";
import { Block } from "./parts";

const Facts = styled.dl`
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  align-items: center;
  gap: 6px 16px;
  margin: 0;
  dt { color: ${({ theme }) => theme.color.textDim}; }
  dd { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 4px 10px; margin: 0; text-align: right; user-select: text; }
`;

/** 没动过的边界有这么宽，写出来没有意义。 */
const WIDEST = 59_999_968;

/** 这个世界的底细：种子、多大、出生点、边界，和「现在存盘」。 */
export function About() {
  const info = world.use((view) => view.info);
  const running = useServer().phase === "running";
  const [saving, setSaving] = useState(false);
  if (!info) return null;
  const save = async () => {
    setSaving(true);
    if (await told(saveWorld(), "没存成")) toastStore.push({ kind: "success", title: "存好了", body: "全都写进硬盘了。", icon: "chest" });
    setSaving(false);
  };
  const border = info.borders.find(({ dim, size }) => dim === "minecraft:overworld" && size < WIDEST);
  return (
    <Block title={`世界「${info.name}」`}>
      <Facts>
        <dt>种子</dt>
        <dd>{info.seed}<Button type="button" $size="small" aria-label="复制种子" onClick={() => void copyValue("种子", info.seed, {})}>复制</Button></dd>
        <dt>存盘</dt>
        <dd>
          {!info.autosave && "自动存盘关着，"}{info.lastSavedMs === null ? "还没存过" : `${formatAgo(info.lastSavedMs)}存过`}
          {running && <Button type="button" $size="small" disabled={saving} onClick={() => void save()}>{saving ? "正在存…" : "现在存盘"}</Button>}
        </dd>
        <dt>出生点</dt><dd>{dimensionName(info.spawn.dim)} {placeText(info.spawn.x, info.spawn.y, info.spawn.z)}</dd>
        {border && <><dt>世界边界</dt><dd>边长 {formatNumber(border.size)} 格，中心 {placeText(border.x, null, border.z)}</dd></>}
        {info.size && <><dt>多大</dt><dd>{formatBytes(info.size.bytes)}，磁盘还剩 {formatBytes(info.size.diskFree)}</dd></>}
      </Facts>
    </Block>
  );
}
