import { css, keyframes } from "styled-components";

/** 材质平铺：16×16 的瓦片放大两倍，一个纹素就是一个美术像素。 */
export const tiled = (name: string) => css`
  background-image: var(--tex-${name});
  background-size: 32px 32px;
  image-rendering: pixelated;
`;

/** 文字的硬投影，没有模糊。 */
export const textShadow = (color?: string) => css`
  text-shadow: ${color ? `2px 2px 0 ${color}` : "var(--shadow)"};
`;

/** 「屏幕」面板：黑描边、内侧上亮下暗的斜面、半透明深色底加一层颗粒。 */
export const screenSurface = css`
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => theme.color.screen};
  background-image: ${({theme})=>theme.light ? "none" : "var(--tex-grain)"};
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 ${({ theme }) => theme.color.screenLight},
    inset -2px -2px 0 0 ${({ theme }) => theme.color.screenShade},
    4px 4px 0 0 rgba(0, 0, 0, 0.35);
`;

/** 往下凹的井：左上暗、右下亮。 */
export const wellSurface = css`
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.color.well};
  box-shadow:
    inset 2px 2px 0 0 rgba(0, 0, 0, 0.55),
    inset -2px -2px 0 0 rgba(255, 255, 255, 0.07);
`;

export const focusRing = css`
  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: 2px;
  }
`;

const rise = keyframes`
  from {
    opacity: 0;
    transform: translate3d(0, calc(var(--enter-direction, 1) * 12px), 0);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

/**
 * 页面里的一块内容进场：滑动 12px 并淡入，`index` 越大越晚出发，一块接一块。
 * 方向由外层的 `--enter-direction` 决定：往下面的页切是从下往上，往上切反过来。
 * 系统要求减少动效时直接出现。
 */
export const enter = (index = 0) => css`
  animation: ${rise} ${({ theme }) => theme.motion.enter}ms ${({ theme }) => theme.motion.ease}
    ${({ theme }) => index * theme.motion.stagger}ms backwards;

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

/** 单行省略，完整内容由调用方放在 title 中。 / Single line with the full value in title. */
export const truncate = css`
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
`;

/** 轻量更新时仅移动两个美术像素。 / Move two art pixels on a small update. */
const reveal = keyframes`
  from { opacity: 0; transform: translateY(4px); }
  to { opacity: 1; transform: none; }
`;

export const appear = css`
  @media (prefers-reduced-motion: no-preference) {
    animation: ${reveal} ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.ease} backwards;
  }
`;

/** 列表行、筛选标签和小图标按钮的手感：指着时里面的图标跳一下，按下去整个沉 1px。 / Icons hop, presses sink. */
export const springy = css`
  @media (prefers-reduced-motion: no-preference) {
    transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring};
    & > svg { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    @media (hover: hover) {
      &:hover:not(:disabled) > svg { transform: scale(1.15); }
    }
    &:active:not(:disabled) {
      transform: translateY(1px);
      transition-duration: 40ms;
    }
    &:active:not(:disabled) > svg { transform: scale(0.94); }
  }
`;

/** 分类和列表共用的当前行。 / Current item in a category or list. */
export const selection = css`
  border: 2px solid transparent;
  background: none;
  ${focusRing}
  ${springy}

  &:hover {
    background: ${({ theme }) => theme.color.hover};
    color: ${({theme})=>theme.color.text};
  }

  &[aria-current="true"] {
    border-color: ${({ theme }) => theme.color.greenDeep};
    background: rgba(86, 166, 47, 0.2);
    box-shadow: inset 4px 0 0 ${({ theme }) => theme.color.green};
    color: ${({theme})=>theme.color.text};
  }
`;
