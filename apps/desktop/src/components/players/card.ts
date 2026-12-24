import styled from "styled-components";

import { wellSurface } from "../../theme/mixins";

/** 玩家页各个标签共用的卡片。 / Cards shared by the tabs of the players page. */
export const CardScroll = styled.div`
  flex: 1;
  min-height: 0;
  margin-right: -8px;
  /* 上面留一点，第一排卡片浮起来时不会被裁掉。 */
  margin-top: -4px;
  padding: 4px 8px 4px 0;
  overflow-y: auto;
  p[role="alert"] { margin-top: 12px; color: ${({ theme }) => theme.color.red}; }
`;

export const CardGrid = styled.ul`
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(400px, 100%), 1fr));
  gap: var(--gap);
  margin: 0;
  padding: 0;
  list-style: none;
`;

export const PlayerSurface = styled.li`
  ${wellSurface}
  position: relative;
  display: flex;
  flex-wrap: wrap;
  container-type: inline-size;
  align-items: center;
  gap: 8px var(--gap);
  min-width: 0;
  padding: 10px var(--gap);
  /* 几百人时，屏幕外的卡片不排版也不画；估的高度（不含内边距）要和画出来的一样，滚动条才不会跳。
     Off-screen cards cost nothing; the estimate matches what is drawn. */
  content-visibility: auto;
  contain-intrinsic-size: auto 56px;

  &:hover, &:focus-within {
    background: ${({ theme }) => theme.color.hover};
    border-color: ${({ theme }) => theme.color.greenDeep};
  }
  /* 整张卡片能点：指着时浮起一点，按下沉一点，头像跟着跳。按在里面的按钮上时卡片不动。 */
  @media (prefers-reduced-motion: no-preference) {
    transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring};
    & img { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    @media (hover: hover) {
      &:hover { transform: translateY(-2px); }
      &:hover img { transform: scale(1.06); }
    }
    &:has([data-open]:active) { transform: translateY(1px); transition-duration: 40ms; }
  }
`;

/** 名字就是打开详情的按钮，点得到的地方铺满整张卡片；别的按钮叠在它上面。 */
export const CardLink = styled.button.attrs({ "data-open": "" } as object)`
  max-width: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.text};
  text-align: left;
  overflow-wrap: anywhere;
  &::after { content: ""; position: absolute; inset: 0; }
  &:hover { color: ${({ theme }) => theme.color.gold}; }
  &:focus-visible { outline: none; }
  &:focus-visible::after { outline: 2px solid ${({ theme }) => theme.color.gold}; outline-offset: -2px; }
`;
