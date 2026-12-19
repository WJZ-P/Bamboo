import type { ReactNode } from "react";
import styled from "styled-components";

import { Item, type ItemName } from "../../art/Pix";
import { screenSurface, textShadow, wellSurface } from "../../theme/mixins";

/** 「屏幕」面板：压在背景世界上的深色半透明面板，页面的主体都用它。 */
export const Panel = styled.section`
  ${screenSurface}
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  padding: var(--gap) var(--inset) var(--inset);
`;

/** 面板里往下凹的一块，放日志、数据。 */
export const Well = styled.div`
  ${wellSurface}
`;

const Header = styled.header`
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--gap);
  min-height: var(--header);
  margin-bottom: var(--gap);
  @media (max-width: 600px) { flex-wrap: wrap; }
`;

const Title = styled.h2`
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  white-space: nowrap;
  ${textShadow()}
`;

const Aside = styled.div`
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  margin-left: auto;
  @media (max-width: 600px) {
    display: contents;
    & > :first-child { margin-left: auto; }
    & > label { width: 100%; }
  }
`;

interface PanelHeaderProps {
  title: ReactNode;
  icon?: ItemName | "head" | "grass";
  children?: ReactNode;
  id?: string;
}

export function PanelHeader({ title, icon, children, id }: PanelHeaderProps) {
  return (
    <Header>
      {icon && <Item name={icon} />}
      <Title id={id}>{title}</Title>
      {children && <Aside>{children}</Aside>}
    </Header>
  );
}

/** 「容器」面板：浅灰的箱子界面，只给弹窗用。 */
export const Container = styled.section`
  padding: 18px 20px 20px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.color.container};
  box-shadow:
    inset 4px 4px 0 0 ${({ theme }) => theme.color.containerLight},
    inset -4px -4px 0 0 ${({ theme }) => theme.color.containerShade},
    8px 8px 0 0 rgba(0, 0, 0, 0.45);
  color: ${({ theme }) => theme.color.containerText};
`;

/** 物品格：浅色容器里的凹槽，或者深色面板上的暗格。 */
export const Slot = styled.div<{ $size?: number; $dark?: boolean }>`
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  width: ${({ $size = 48 }) => $size}px;
  height: ${({ $size = 48 }) => $size}px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme, $dark }) => ($dark ? "rgba(0, 0, 0, 0.5)" : theme.color.slot)};
  box-shadow: ${({ theme, $dark }) =>
    $dark
      ? "inset 2px 2px 0 0 rgba(0, 0, 0, 0.6), inset -2px -2px 0 0 rgba(255, 255, 255, 0.1)"
      : `inset 2px 2px 0 0 ${theme.color.slotShade}, inset -2px -2px 0 0 ${theme.color.containerLight}`};
`;

/** 细的分隔线：一暗一亮两条，像刻进去的槽。 */
export const Rule = styled.hr`
  flex: none;
  height: 4px;
  margin: 12px 0;
  border: 0;
  background: linear-gradient(rgba(0, 0, 0, 0.5) 50%, ${({ theme }) => theme.color.rule} 50%);
`;
