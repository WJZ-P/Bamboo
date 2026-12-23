import { css } from "styled-components";

/**
 * 部件共用的几段样式。颜色、尺寸都用 `theme/base.css` 里的变量。
 *
 * Style fragments shared by the parts. Colours and measures are the variables in `theme/base.css`.
 */
export const media = {
  phone: "@media (max-width: 767px)",
  narrow: "@media (max-width: 1099px)",
  /** 手指点的，不管屏幕多宽：能按的一律至少 44 像素。 / Fingers need 44 pixels at any width. */
  touch: "@media (max-width: 767px), (pointer: coarse)",
  /** 悬停的样子只给真有鼠标的，不然手机上点完会一直亮着。 */
  mouse: "@media (hover: hover)",
} as const;

/** 放不下就省略，完整的由调用方放进 `title`。 */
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
  scrollbar-width: thin;
  scrollbar-color: var(--line) transparent;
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

/** 按得下去的东西底边压着一道，按下时没了。 */
export const pressable = css`
  box-shadow: inset 0 calc(var(--dot) * -1) 0 var(--shade);

  &:active:not(:disabled, [aria-disabled="true"]) {
    padding-top: var(--dot);
    box-shadow: none;
  }
`;
