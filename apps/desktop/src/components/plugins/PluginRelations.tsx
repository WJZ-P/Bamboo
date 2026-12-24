import { useMemo } from "react";
import styled from "styled-components";

import type { PluginView } from "../../api/bamboo";
import { Glyph } from "../../art/Pix";
import { pluginRelations, type PluginRelation } from "../../lib/pluginRelations";
import { STATE_LABELS } from "../../lib/plugins";
import { focusRing } from "../../theme/mixins";

const Box = styled.details`
  font-size: 14px;
  line-height: 21px;
  summary {
    cursor: pointer;
    color: ${({ theme }) => theme.color.green};
    padding-block: 5px;
    ${focusRing}
  }
  summary span, p { color: ${({ theme }) => theme.color.textDim}; }
  h4 { margin: 8px 0 4px; font-weight: normal; }
  ul { list-style: none; margin: 0; padding: 0; }
  li { border-top: 2px solid ${({ theme }) => theme.color.rule}; }
  p { margin-top: 8px; }
`;

const Row = styled.div`
  display: flex;
  align-items: center;
  width: 100%;
  gap: 8px;
  min-height: 44px;
  padding: 6px;
  text-align: left;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.text};
  overflow-wrap: anywhere;
  span { min-width: 0; margin-right: auto; }
  small { display: block; font-size: 14px; color: ${({ theme }) => theme.color.textDim}; }
  svg { color: ${({ theme }) => theme.color.green}; }
  strong { font-weight: normal; color: ${({ theme }) => theme.color.gold}; }
  &:is(button):hover { background: ${({ theme }) => theme.color.hover}; }
  ${focusRing}
`;

interface Props {
  plugins: PluginView[];
  current: PluginView;
  visible: PluginView[];
  navigate: (target: PluginView) => void;
}

export function PluginRelations({ plugins, current, visible, navigate }: Props) {
  const { required, optional, dependents, ambiguous } = useMemo(
    () => pluginRelations(plugins, current), [plugins, current],
  );
  const hits = useMemo(() => new Set(visible), [visible]);
  if (!required.length && !optional.length && !dependents.length && !ambiguous) return null;

  const section = (title: string, relations: PluginRelation[], reverse = false) => {
    if (!relations.length) return null;
    return (
      <>
        <h4>{title}</h4>
        <ul aria-label={title}>
          {relations.map(({ id, requirement, optional, issue, target }, index) => {
            const hidden = target && !hits.has(target);
            const range = reverse ? (optional ? "可选 · 要求本插件" : "必需 · 要求本插件") : "要求版本";
            const label = (
              <span>
                {id} · {range} {requirement}
                {target
                  ? <small>发现{target.version ? ` v${target.version}` : "未知版本"} · {STATE_LABELS[target.state]}</small>
                  : <small>{issue}</small>}
                {hidden && <strong>清除筛选后查看</strong>}
              </span>
            );
            return (
              <li key={`${id}:${index}`}>
                {target ? (
                  <Row as="button" type="button" onClick={() => navigate(target)}>
                    {label}<Glyph name="chevronRight" />
                  </Row>
                ) : <Row>{label}</Row>}
              </li>
            );
          })}
        </ul>
      </>
    );
  };

  return (
    <Box open={current.reason === "dependency" || current.reason === "cycle"}>
      <summary>
        依赖关系 <span>· 必需 {required.length} · 可选 {optional.length}{!ambiguous && ` · 被依赖 ${dependents.length}`}</span>
      </summary>
      {section("必需依赖", required)}
      {section("可选依赖", optional)}
      {section("依赖本插件", dependents, true)}
      {ambiguous && <p>插件 ID 重复或清单有错，暂不列出依赖本插件的条目。</p>}
      <p>版本要求来自清单。找到同名 ID 不代表版本符合要求。</p>
    </Box>
  );
}
