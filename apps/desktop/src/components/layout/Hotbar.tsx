import styled from "styled-components";

import { Item, type ItemName } from "../../art/Pix";
import { PAGES, type PageId, useNav } from "../../state/nav";
import { useServer } from "../../state/ServerContext";
import { useSettingsDraft } from "../../state/SettingsDraft";
import { textShadow } from "../../theme/mixins";

const SLOT = 60;
const STEP = 88;

const Nav = styled.nav`
  position: relative;
  z-index: 10;
  display: flex;
  flex: none;
  flex-direction: column;
  align-items: center;
  width: ${({ theme }) => theme.layout.hotbar}px;
  padding: 18px 0 12px;
`;

const Track = styled.div`
  position: relative;
  display: flex;
  flex-direction: column;
`;

/** 选中框：比格子大一圈的白色粗框，在格子之间滑动（只动 `transform`）。 */
const Selector = styled.div`
  position: absolute;
  top: -4px;
  left: 50%;
  width: ${SLOT + 8}px;
  height: ${SLOT + 8}px;
  margin-left: -${(SLOT + 8) / 2}px;
  border: 4px solid #ffffff;
  box-shadow:
    0 0 0 2px ${({ theme }) => theme.color.ink},
    inset 0 0 0 2px ${({ theme }) => theme.color.ink};
  pointer-events: none;
  transition: transform ${({ theme }) => theme.motion.quick} ${({ theme }) => theme.motion.ease};
  will-change: transform;

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const Entry = styled.button`
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  width: ${({ theme }) => theme.layout.hotbar}px;
  height: ${STEP}px;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${textShadow("rgba(0, 0, 0, 0.9)")}

  &[aria-current="page"] {
    color: #ffffff;
  }

  &:focus-visible {
    outline: none;
  }
`;

/** 快捷栏的一格：半透明的暗格，四边一圈灰框。 */
const Cell = styled.span`
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  width: ${SLOT}px;
  height: ${SLOT}px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: rgba(8, 9, 14, 0.62);
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.28),
    inset -2px -2px 0 0 rgba(255, 255, 255, 0.1),
    inset 4px 4px 0 0 rgba(0, 0, 0, 0.35);
  transition: transform ${({ theme }) => theme.motion.press} ease-out;

  ${Entry}:hover & {
    background: rgba(40, 42, 54, 0.72);
  }

  ${Entry}:active & {
    transform: translateY(2px);
  }

  ${Entry}:focus-visible & {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: 6px;
  }
`;

/** 格子右下角的数字，像物品的堆叠数。 */
const Count = styled.span`
  position: absolute;
  right: 3px;
  bottom: -1px;
  color: #ffffff;
  font-size: ${({ theme }) => theme.font.body};
  line-height: 1;
  ${textShadow("#1c1c22")}
`;

/** 格子右上角的金色方点：设置页有改了还没保存的项。 */
const Unsaved = styled.span`
  position: absolute;
  top: 4px;
  right: 4px;
  width: 8px;
  height: 8px;
  background: ${({ theme }) => theme.color.gold};
  box-shadow: 2px 2px 0 0 rgba(0, 0, 0, 0.7);
`;

/** 左上角的数字键提示。 */
const Key = styled.span`
  position: absolute;
  top: 2px;
  left: 5px;
  color: rgba(255, 255, 255, 0.45);
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 1;
  text-shadow: none;
`;

const Label = styled.span`
  margin-top: 6px;
  line-height: 20px;
`;

const Footer = styled.div`
  margin-top: auto;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  text-align: center;
  ${textShadow("rgba(0, 0, 0, 0.9)")}
`;

const ICONS: Record<PageId, ItemName | "head" | "grass"> = {
  overview: "grass",
  console: "terminal",
  players: "head",
  plugins: "plugin",
  settings: "gear",
};

/**
 * 侧栏做成一条竖着的快捷栏：五个物品格直接浮在世界上，选中框在格子之间滑动，
 * 数字键 1–5 也能切页。「玩家」那一格右下角像物品堆叠数一样写着在线人数。
 */
export function Hotbar() {
  const { page, go } = useNav();
  const { snapshot } = useServer();
  const { unsaved } = useSettingsDraft();
  const index = PAGES.findIndex(({ id }) => id === page);
  const online = snapshot?.running ? snapshot.players.length : 0;

  return (
    <Nav aria-label="页面导航">
      <Track>
        <Selector style={{ transform: `translateY(${index * STEP}px)` }} />
        {PAGES.map(({ id, label }, position) => (
          <Entry
            key={id}
            type="button"
            aria-current={id === page ? "page" : undefined}
            title={`${label}（按 ${position + 1}）`}
            onClick={() => go(id)}
          >
            <Cell>
              <Key aria-hidden>{position + 1}</Key>
              <Item name={ICONS[id]} scale={3} />
              {id === "players" && online > 0 && <Count aria-label={`${online} 人在线`}>{online}</Count>}
              {id === "settings" && unsaved > 0 && (
                <Unsaved role="img" aria-label={`${unsaved} 项设置还没保存`} title={`${unsaved} 项设置还没保存`} />
              )}
            </Cell>
            <Label>{label}</Label>
          </Entry>
        ))}
      </Track>
      <Footer>
        MC {snapshot?.gameVersion ?? "-"}
        <br />
        协议 {snapshot?.protocolVersion ?? "-"}
      </Footer>
    </Nav>
  );
}
