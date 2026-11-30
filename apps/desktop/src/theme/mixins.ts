import { css, keyframes } from "styled-components";

/** 材质平铺：16×16 的瓦片放大两倍，一个纹素就是一个美术像素。 */
export const tiled = (name: string) => css`
  background-image: var(--tex-${name});
  background-size: 32px 32px;
  image-rendering: pixelated;
`;

/** 文字的硬投影，没有模糊。 */
export const textShadow = (color = "rgba(0, 0, 0, 0.75)") => css`
  text-shadow: 2px 2px 0 ${color};
`;

/** 「屏幕」面板：黑描边、内侧上亮下暗的斜面、半透明深色底加一层颗粒。 */
export const screenSurface = css`
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => theme.color.screen};
  background-image: var(--tex-grain);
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
  animation: ${rise} ${({ theme }) => theme.motion.enter} ${({ theme }) => theme.motion.easeOut}
    ${index * 45}ms backwards;

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;
