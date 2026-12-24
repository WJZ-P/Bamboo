import { css, keyframes } from "styled-components";

/**
 * 部件共用的几段样式：材质面、斜面、井、悬停。颜色是 `theme/base.css` 里的变量，材质是 `theme/textures.ts`
 * 画的 `--tex-…`。
 *
 * Shared fragments: textured faces, bevels, wells and hovers. Colours are the variables of
 * `theme/base.css`; textures are the `--tex-…` that `theme/textures.ts` paints.
 */
export const media = {
  phone: "@media (max-width: 767px)",
  narrow: "@media (max-width: 1099px)",
  /** 手指点的，不管屏幕多宽：能按的一律至少 44 像素。 / Fingers need 44 pixels at any width. */
  touch: "@media (max-width: 767px), (pointer: coarse)",
  /** 悬停的样子只给真有鼠标的，不然手机上点完会一直亮着。 */
  mouse: "@media (hover: hover)",
} as const;

/** 放不下就省略，完整的由调用方放进提示。 */
export const cut = css`
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
`;

/** 自己滚动的一块。 */
export const scroll = css`
  overflow-y: auto;
  overscroll-behavior: contain;
`;

/** 看不见但读屏念得到。 / Hidden from sight, read by screen readers. */
export const unseen = css`
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
`;

/** 平铺一种材质，一个纹素正好一个美术像素。 */
export const tiled = (name: "stone" | "bamboo" | "redstone" | "plank" | "deepslate" | "grain") => css`
  background-image: var(--tex-${name});
  background-size: 32px 32px;
  image-rendering: pixelated;
`;

/** 深色面上的字色。灰箱子里的按钮、输入框也是深色面，要把字色换回来。 / Light text for dark faces. */
export const onDark = css`
  --text: #ffffff;
  --dim: #b9bcc8;
  --gold: #ffd83d;
  --green: #80ff20;
  --bad: #ff8a7a;
  --shadow: 2px 2px 0 rgb(0 0 0 / 0.75);
  --edge: #ffffff;
  color: var(--text);
  text-shadow: var(--shadow);
`;

/** 浅灰箱子面上的字色。 / Dark text for the light chest face. */
export const onLight = css`
  --text: #2c2c30;
  --dim: #46464c;
  --gold: #2c2c30;
  --green: #1f5a12;
  --bad: #8f1511;
  --shadow: none;
  --edge: #000000;
  --focus: #1d4fb8;
  color: var(--text);
  text-shadow: none;
`;

/** 深色窗口：黑描边、上亮下暗、颗粒。 */
export const windowFace = css`
  border: 2px solid #000000;
  background-color: rgb(16 19 26 / 0.93);
  ${tiled("grain")}
  box-shadow:
    inset 2px 2px 0 rgb(255 255 255 / 0.2),
    inset -2px -2px 0 rgb(0 0 0 / 0.55),
    6px 6px 0 rgb(0 0 0 / 0.35);
  ${onDark}
`;

/** 浅灰的箱子界面。 */
export const chestFace = css`
  border: 2px solid #000000;
  background: #c6c6c6;
  box-shadow:
    inset 4px 4px 0 #ffffff,
    inset -4px -4px 0 #555555,
    8px 8px 0 rgb(0 0 0 / 0.45);
  ${onLight}
`;

/** 往下凹的一格。 */
export const wellFace = css`
  border: 2px solid #000000;
  background-color: rgb(0 0 0 / 0.5);
  box-shadow:
    inset 2px 2px 0 rgb(0 0 0 / 0.6),
    inset -2px -2px 0 rgb(255 255 255 / 0.16);
`;

/** 图标晃一下。 */
export const nudge = keyframes`
  40% { transform: translateY(-4px) rotate(-8deg); }
`;

/** 物品在手里上下飘。 */
export const bob = keyframes`
  from { transform: translateY(0); }
  to { transform: translateY(-4px); }
`;

/** 窗口冒出来。 */
export const opening = keyframes`
  from { opacity: 0; transform: translateY(18px) scale(0.95); }
`;

/** 往下展开。 */
export const unroll = keyframes`
  from { transform: scaleY(0.1); }
`;

export const shake = keyframes`
  0% { transform: translate(2px, 2px); }
  50% { transform: translate(-2px, 2px); }
`;

/** 没做成：左右晃几下。 */
export const refuse = keyframes`
  20%, 60% { transform: translateX(-4px); }
  40%, 80% { transform: translateX(4px); }
`;
