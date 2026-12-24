import { useState } from "react";
import styled from "styled-components";

import type { ServerSettings } from "../../api/bamboo";
import { FIELDS } from "../../settings/fields";
import { compareSettings, incomingPatch } from "../../settings/merge";
import { Button, Modal } from "../ui";

const Sheet = styled.div`
  display: grid;
  gap: 12px;
  min-height: 0;
  overflow: auto;
  overflow-wrap: anywhere;

  h2 { font-size: ${({ theme }) => theme.font.title}; line-height: 30px; }
  ul { list-style: none; padding: 0; margin: 0; }
  li {
    padding-block: 8px;
    border-top: 2px solid ${({ theme }) => theme.color.containerShade};
  }
  li > span { margin-left: 8px; font-size: 14px; }
  label { display: flex; align-items: center; gap: 8px; cursor: pointer; }
  input { width: 16px; height: 16px; flex: none; accent-color: #295918; }
  footer { display: flex; flex-wrap: wrap; gap: 8px; }
  footer button { flex: 1; }
`;

type Key = keyof ServerSettings;

function summary(key: Key, value: ServerSettings[Key]) {
  if (key === "forwardingSecret") return "（隐藏）";
  if (typeof value === "boolean") return value ? "开启" : "关闭";
  if (typeof value === "number" && !Number.isFinite(value)) return "输入未完成";
  const field = FIELDS.find(f => f.key === key);
  if (field?.control === "select" || field?.control === "choice") {
    return field.options.find(option => option.value === value)?.label ?? String(value);
  }
  return String(value).slice(0, 100) + (String(value).length > 100 ? "…" : "") || "（空）";
}

export function ReviewChanges({ base, mine, current, cancel, apply }: {
  base: ServerSettings;
  mine: ServerSettings;
  current: ServerSettings;
  cancel: () => void;
  apply: (values: Partial<ServerSettings>) => void;
}) {
  const [take, setTake] = useState(() => new Set<Key>());
  const { changed, conflicts } = compareSettings(base, mine, current);
  return (
    <Modal labelledBy="settings-conflict" onClose={cancel}>
      <Sheet>
        <h2 id="settings-conflict">服务器配置已有更新</h2>
        <p>没有写入文件。先核对这 {changed.length} 项更新，再回到设置页检查草稿并保存。</p>
        {conflicts.length > 0 && <p>有 {conflicts.length} 项两边都改了。请选择要保留的值。</p>}
        <ul>
          {changed.map(key => (
            <li key={key}>
              <strong>{FIELDS.find(f => f.key === key)?.label ?? key}</strong>
              {conflicts.includes(key) ? (["mine", "latest"] as const).map(source => (
                <label key={source}>
                  <input type="radio" name={key} checked={take.has(key) === (source === "latest")}
                    onChange={() => {
                      const next = new Set(take);
                      if (source === "latest") next.add(key);
                      else next.delete(key);
                      setTake(next);
                    }} />
                  {source === "latest" ? "服务器" : "我的草稿"}：{summary(key, source === "latest" ? current[key] : mine[key])}
                </label>
              )) : <span>同步为：{summary(key, current[key])}</span>}
            </li>
          ))}
        </ul>
        <footer>
          <Button type="button" onClick={cancel}>取消</Button>
          <Button type="button" $variant="bamboo" onClick={() => apply(incomingPatch(base, mine, current, take))}>
            更新草稿
          </Button>
        </footer>
      </Sheet>
    </Modal>
  );
}
